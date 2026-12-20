//! Structured bot log lines, format `SC1` (`docs/log-format.md`; P0-TASKS
//! S3; DESIGN v1.0 4.4, 4.7, 2.8).
//!
//! The bot writes machine-readable lines through the engine's `log` call:
//! operation and engagement lifecycles (the labels of the
//! engagement-predictor), decisions, the tactic solver's candidates and
//! picks, prediction inputs, faults and budget warnings. Free text (banter)
//! goes through the same call and never starts with `SC1 `.
//!
//! One line: `SC1 <rec> q=<seq> t=<frame> <field>=<value> ...`: ASCII,
//! single spaces, every field of the record present and in the order of
//! its [`RecSpec`], `-` for an absent optional value, at most [`MAX_LINE`]
//! bytes. [`RECORDS`] is the whole schema; the test `schema_file_is_current`
//! keeps `docs/log-format.schema.tsv`, which the Python parser
//! (`eval/botlog.py`) loads, identical to it.
//!
//! [`Writer`] numbers the lines, keeps to a per-frame line budget (the
//! engine keeps 256 lines between two drains, shared by every module) and
//! reports what it had to drop in a `gap` line. [`ContactWindow`] is the
//! engagement rule: one engagement per operation and continuous contact
//! window. [`Who`] hashes an engagement's participants.

/// First word of every structured line: format family and version.
pub const TAG: &str = "SC1";
/// Longest line body (what the bot passes to `log`), in bytes.
pub const MAX_LINE: usize = 160;
/// Most fields a record has after `q` and `t`.
pub const MAX_FIELDS: usize = 12;
/// Most values in a list field.
pub const LIST_MAX: usize = 8;
/// Probability 1 in a [`Probs`] list (M2 S0 `xp p=`: units of 1/100000).
pub const PROB_ONE: i32 = 100_000;
/// Lines the engine keeps between two drains, for every module together
/// (vera20k `ext_state::LOG_KEPT`); past it the oldest are dropped.
pub const ENGINE_LOG_KEPT: u16 = 256;
/// Default structured lines a bot writes per frame: the engine's 256 kept
/// lines shared by up to eight bot seats, with 8 left for other modules and
/// free text (8 x 31 = 248).
pub const DEFAULT_LINES_PER_FRAME: u16 = 31;
/// Default frames without contact that close an engagement's window.
pub const CONTACT_GAP_FRAMES: u16 = 90;
/// Frames after a prediction in which its labels are taken (DESIGN 4.4:
/// 900 frames for the exchange).
pub const LABEL_HORIZON_FRAMES: u32 = 900;
/// Operations the engine charges for one `log` call before the bytes.
pub const LOG_CALL_OPS: u32 = 50;
/// Worst-case operations of one structured line, formatting included, for
/// the scheduler's declared cost (DESIGN 2.8 strategy 1). Not measured: an
/// estimate (about 20 instructions per byte written plus the host call),
/// to be replaced by the engine's count from a W4-style micro-benchmark.
pub const LINE_OPS_ESTIMATE: u32 = 4_000;

/// Operations the engine charges for one `log` call of `len` bytes: the
/// host call plus one per copied byte (vera20k `wasm-ext` `host::log`).
/// Formatting the line in the module costs extra instructions.
pub const fn log_host_ops(len: usize) -> u32 {
    LOG_CALL_OPS + len as u32
}

/// Log classes: a [`Writer`] sends a record only when its class bit is in
/// the mask.
pub mod class {
    /// Session, operations, engagements, faults, budget, gaps.
    pub const CORE: u8 = 1;
    /// Decisions and the tactic solver's thinks and candidates.
    pub const DECIDE: u8 = 2;
    /// Predictions and their features (engagement-predictor inputs).
    pub const LEARN: u8 = 4;
    /// Everything.
    pub const ALL: u8 = CORE | DECIDE | LEARN;
    /// Names, by bit, as the schema file writes them.
    pub const NAMES: [(&str, u8); 3] = [("core", CORE), ("decide", DECIDE), ("learn", LEARN)];
}

// ------------------------------------------------------------------- types

/// A fixed word list: a token field's value is one of its words.
#[derive(Debug, PartialEq, Eq)]
pub struct Vocab {
    pub name: &'static str,
    pub words: &'static [&'static str],
}

impl Vocab {
    /// The index of `word`.
    pub fn index(&self, word: &str) -> Option<u8> {
        self.words.iter().position(|w| *w == word).map(|i| i as u8)
    }

    fn max_len(&self) -> usize {
        self.words.iter().map(|w| w.len()).max().unwrap_or(0)
    }
}

/// A field's value type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ty {
    /// 0..=65535.
    N,
    /// 0..=4294967295.
    U,
    /// i32.
    I,
    /// Permille, 0..=1000.
    Pm,
    /// 0 or 1.
    B,
    /// A cell `x,y`, each 0..=65535.
    Pt,
    /// u32 as exactly 8 lowercase hex digits.
    Hex,
    /// One word of the vocabulary.
    Tok(&'static Vocab),
    /// 1..=[`LIST_MAX`] i32 values, comma-separated.
    List,
    /// 1..=[`LIST_MAX`] probabilities, each 0..=[`PROB_ONE`],
    /// comma-separated (M2 S0, appended).
    Probs,
}

impl Ty {
    /// The name the schema file uses.
    pub fn code(self) -> &'static str {
        match self {
            Ty::N => "n",
            Ty::U => "u",
            Ty::I => "i",
            Ty::Pm => "pm",
            Ty::B => "b",
            Ty::Pt => "pt",
            Ty::Hex => "hex",
            Ty::Tok(_) => "tok",
            Ty::List => "list",
            Ty::Probs => "probs",
        }
    }

    /// The widest value text of this type.
    pub fn max_width(self) -> usize {
        match self {
            Ty::N => 5,
            Ty::U => 10,
            Ty::I => 11,
            Ty::Pm => 4,
            Ty::B => 1,
            Ty::Pt => 11,
            Ty::Hex => 8,
            Ty::Tok(vocab) => vocab.max_len(),
            Ty::List => LIST_MAX * 11 + (LIST_MAX - 1),
            Ty::Probs => LIST_MAX * 6 + (LIST_MAX - 1),
        }
    }
}

/// One field of a record.
#[derive(Debug, PartialEq, Eq)]
pub struct FieldSpec {
    pub name: &'static str,
    pub ty: Ty,
    /// Whether the value may be absent (`-`).
    pub opt: bool,
}

/// One record type: its tag (the second word), class and fields in order.
#[derive(Debug, PartialEq, Eq)]
pub struct RecSpec {
    pub tag: &'static str,
    pub class: u8,
    pub fields: &'static [FieldSpec],
}

impl RecSpec {
    /// The longest line this record can make.
    pub fn max_len(&self) -> usize {
        let header = TAG.len() + 1 + self.tag.len() + " q=".len() + 5 + " t=".len() + 10;
        header
            + self
                .fields
                .iter()
                .map(|f| 2 + f.name.len() + f.ty.max_width())
                .sum::<usize>()
    }

    /// The index of field `name`.
    pub fn field(&self, name: &str) -> Option<usize> {
        self.fields.iter().position(|f| f.name == name)
    }
}

/// A cell (map coordinates).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub x: u16,
    pub y: u16,
}

/// A permille value, 0..=1000 (a larger one is a format error).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Permille(pub u16);

/// A u32 written as 8 lowercase hex digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hex32(pub u32);

/// Up to [`LIST_MAX`] i32 values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct List {
    len: u8,
    v: [i32; LIST_MAX],
}

impl List {
    /// The list of `values`, or `None` when empty or longer than
    /// [`LIST_MAX`].
    pub fn new(values: &[i32]) -> Option<Self> {
        if values.is_empty() || values.len() > LIST_MAX {
            return None;
        }
        let mut v = [0; LIST_MAX];
        v[..values.len()].copy_from_slice(values);
        Some(Self {
            len: values.len() as u8,
            v,
        })
    }

    pub fn as_slice(&self) -> &[i32] {
        &self.v[..usize::from(self.len)]
    }
}

/// Up to [`LIST_MAX`] probabilities, 1/[`PROB_ONE`] each (a [`List`]
/// whose values are all in 0..=[`PROB_ONE`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Probs(List);

impl Probs {
    /// The list of `values`, or `None` when empty, longer than
    /// [`LIST_MAX`] or a value is outside 0..=[`PROB_ONE`].
    pub fn new(values: &[i32]) -> Option<Self> {
        if !values.iter().all(|p| (0..=PROB_ONE).contains(p)) {
            return None;
        }
        List::new(values).map(Self)
    }

    pub fn as_slice(&self) -> &[i32] {
        self.0.as_slice()
    }
}

/// A field value, as formatted and parsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Val {
    Absent,
    /// N, U, I, Pm, B and Hex values.
    Int(i64),
    Pt(Cell),
    /// The word's index in the field's vocabulary.
    Tok(u8),
    List(List),
}

/// The fields of one record, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Vals {
    len: usize,
    v: [Val; MAX_FIELDS],
}

impl Vals {
    pub const fn new() -> Self {
        Self {
            len: 0,
            v: [Val::Absent; MAX_FIELDS],
        }
    }

    /// Appends `val`; past [`MAX_FIELDS`] it is ignored and the count
    /// check of [`format_vals`] fails.
    pub fn push(&mut self, val: Val) {
        if self.len < MAX_FIELDS {
            self.v[self.len] = val;
        }
        self.len += 1;
    }

    pub fn as_slice(&self) -> &[Val] {
        &self.v[..self.len.min(MAX_FIELDS)]
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Default for Vals {
    fn default() -> Self {
        Self::new()
    }
}

/// Why a line could not be formatted or parsed. `u8` is the field index
/// (after `q` and `t`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineError {
    /// Longer than [`MAX_LINE`].
    TooLong,
    /// Not printable ASCII, or not single-space separated.
    Text,
    /// Does not start with [`TAG`].
    Tag,
    /// Unknown record tag.
    Rec,
    /// `q=` or `t=` missing or out of range.
    Header,
    /// Field name not the expected one at this position.
    Name(u8),
    /// Value not of the field's type or out of range.
    Value(u8),
    /// `-` in a required field.
    Absent(u8),
    /// Too few or too many fields.
    Count,
    /// A feature list's length is not its group's.
    ListLen(u8),
}

/// A field type of the typed records.
pub trait Field {
    const TY: Ty;
    const OPT: bool = false;
    fn val(&self) -> Val;
}

impl Field for u16 {
    const TY: Ty = Ty::N;
    fn val(&self) -> Val {
        Val::Int(i64::from(*self))
    }
}

impl Field for u32 {
    const TY: Ty = Ty::U;
    fn val(&self) -> Val {
        Val::Int(i64::from(*self))
    }
}

impl Field for i32 {
    const TY: Ty = Ty::I;
    fn val(&self) -> Val {
        Val::Int(i64::from(*self))
    }
}

impl Field for bool {
    const TY: Ty = Ty::B;
    fn val(&self) -> Val {
        Val::Int(i64::from(*self))
    }
}

impl Field for Permille {
    const TY: Ty = Ty::Pm;
    fn val(&self) -> Val {
        Val::Int(i64::from(self.0))
    }
}

impl Field for Hex32 {
    const TY: Ty = Ty::Hex;
    fn val(&self) -> Val {
        Val::Int(i64::from(self.0))
    }
}

impl Field for Cell {
    const TY: Ty = Ty::Pt;
    fn val(&self) -> Val {
        Val::Pt(*self)
    }
}

impl Field for List {
    const TY: Ty = Ty::List;
    fn val(&self) -> Val {
        Val::List(*self)
    }
}

impl Field for Probs {
    const TY: Ty = Ty::Probs;
    fn val(&self) -> Val {
        Val::List(self.0)
    }
}

impl<T: Field> Field for Option<T> {
    const TY: Ty = T::TY;
    const OPT: bool = true;
    fn val(&self) -> Val {
        match self {
            Some(v) => v.val(),
            None => Val::Absent,
        }
    }
}

/// A typed record: its schema entry and its values in that order.
pub trait Record {
    const SPEC: RecSpec;
    fn vals(&self) -> Vals;
}

macro_rules! vocab {
    ($(#[$doc:meta])* $name:ident = $vname:literal {
        $($(#[$vdoc:meta])* $var:ident = $word:literal),+ $(,)?
    }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u8)]
        pub enum $name {
            $($(#[$vdoc])* $var),+
        }

        impl $name {
            pub const VOCAB: Vocab = Vocab { name: $vname, words: &[$($word),+] };

            /// The word written for this value.
            pub fn word(self) -> &'static str {
                Self::VOCAB.words[self as usize]
            }
        }

        impl Field for $name {
            const TY: Ty = Ty::Tok(&Self::VOCAB);
            fn val(&self) -> Val {
                Val::Tok(*self as u8)
            }
        }
    };
}

macro_rules! record {
    ($(#[$doc:meta])* $name:ident = $tag:literal, $class:expr;
     $($(#[$fdoc:meta])* $field:ident : $ty:ty),+ $(,)?) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct $name {
            $($(#[$fdoc])* pub $field: $ty),+
        }

        impl Record for $name {
            const SPEC: RecSpec = RecSpec {
                tag: $tag,
                class: $class,
                fields: &[$(FieldSpec {
                    name: stringify!($field),
                    ty: <$ty as Field>::TY,
                    opt: <$ty as Field>::OPT,
                }),+],
            };

            fn vals(&self) -> Vals {
                let mut vals = Vals::new();
                $(vals.push(Field::val(&self.$field));)+
                vals
            }
        }
    };
}

// ------------------------------------------------------------ vocabularies

vocab! {
    /// Tactic family of a candidate or operation (DESIGN 3.1), plus the
    /// reference arm's operations that have no family of their own.
    Fam = "fam" {
        /// Ground main attack.
        Main = "main",
        Harass = "harass",
        /// Air strike.
        Air = "air",
        /// Amphibious landing.
        Amphib = "amphib",
        /// Naval strike.
        Naval = "naval",
        /// Infiltration (spies, engineers, Tanya, ...).
        Infil = "infil",
        /// Superweapon or combination.
        Super = "super",
        /// Defence and interception.
        Defend = "defend",
        /// Long-range push (siege).
        Siege = "siege",
        /// Exploration (fair mode).
        Scout = "scout",
        /// Road and bridge control (DESIGN 3.5).
        Road = "road",
        /// sc-port `emerg`: emergency return home.
        Emerg = "emerg",
        /// sc-port `reserve`.
        Reserve = "reserve",
        /// sc-port `sniper`.
        Sniper = "sniper",
        /// sc-port `push`.
        Push = "push",
        // FASTTRACK section 4.2 family names (the words in brackets; the
        // ones longer than 8 letters shortened). Appended: the words above
        // keep their indices.
        /// Superweapons (FASTTRACK 4.2 item 2; DESIGN's `super`).
        Sw = "sw",
        /// Ivan bombs (item 3).
        Ivan = "ivan",
        /// Defence buildings' focus fire (item 4).
        Deffire = "deffire",
        /// Tank bunker and battle bunker posts (item 5).
        Bunker = "bunker",
        /// IFV crews (item 6).
        Crew = "crew",
        /// Home guard reserve (item 7).
        Guard = "guard",
        /// Disguised units (item 8).
        Disguise = "disguise",
        /// Vehicle or building theft (item 9).
        Steal = "steal",
        /// Forward build after a capture (item 10).
        Fwdbuild = "fwdbuild",
        /// Aegis attack (item 11).
        Aegis = "aegis",
        /// Anti-air kiting (item 12).
        Aakite = "aakite",
        /// Fighting retreat (item 13).
        Retreat = "retreat",
        /// Execution guardrails (item 14, `guardrail`).
        Guardrl = "guardrl",
        /// Garrisons (item 15).
        Garrison = "garrison",
        /// Prism and mirage push (item 17, `prism-mirage`).
        Prism = "prism",
        /// Clearing garrisoned buildings (item 18, `ungarrison`).
        Ungarr = "ungarr",
        /// Siege chopper swarm (item 19).
        Schp = "schp",
        /// Dog posts (item 20a).
        Dogpost = "dogpost",
        /// Tower cap (item 20b).
        Towercap = "towercap",
        /// Waypoint marches (item 21).
        Waypoint = "waypoint",
        // FASTTRACK D1/L2 (user 12-19: building and production choices
        // scored by the model): one production decision per factory queue,
        // its candidates (`cx act=`) what that queue could take, or `save`.
        // Appended: the words above keep their indices.
        /// The base's building queue (economy, production, tech, depot,
        /// naval yard, superweapon...).
        ProdBld = "prod_bld",
        /// The defence building queue.
        ProdDef = "prod_def",
        /// The war factory.
        ProdVeh = "prod_veh",
        /// The barracks.
        ProdInf = "prod_inf",
        /// The aircraft factory.
        ProdAir = "prod_air",
        /// The naval yard.
        ProdNav = "prod_nav",
        // FASTTRACK lanes after D1/L2 (their decisions are text lines for
        // now, read by eval/botlog.py `lanes`; these words let them become
        // `cd` records). M's march is `waypoint`, T1's air strike `air`.
        // Appended: the words above keep their indices.
        /// D3: incoming ground attacks read ahead, the home guard's front
        /// (stand at the entrance or fall back) and the second front.
        Front = "front",
        /// Y: mobile anti-air (stations, escort, interception, ship AA).
        Aa = "aa",
        /// J: base and expansion siting (fields, deploy sites).
        Site = "site",
    }
}

vocab! {
    /// What a candidate does (`cx act=`): a think's candidates `go` (run
    /// the family's operation at its target with its force); a fight's
    /// `hold` (keep fighting) and `retr` (fall back).
    Act = "act" {
        Go = "go",
        Hold = "hold",
        Retr = "retr",
        Other = "other",
        // FASTTRACK L2: production candidates (`cd fam=prod_*`), appended.
        // Building roles:
        Power = "power",
        Refinery = "refinery",
        Barracks = "barracks",
        /// War factory.
        Warfact = "warfact",
        Radar = "radar",
        /// Service depot (repairs).
        Depot = "depot",
        /// Battle lab.
        Lab = "lab",
        /// Ore purifier.
        Purifier = "purifier",
        /// Industrial plant.
        Plant = "plant",
        /// Ground defence building.
        Defense = "defense",
        /// Anti-air defence building.
        Aadef = "aadef",
        Airfield = "airfield",
        /// Naval yard.
        Navyard = "navyard",
        /// Superweapon building.
        Sw = "sw",
        /// Build nothing now: keep the money.
        Save = "save",
        // Unit classes (the queue's rule picks the type within the class):
        /// Main battle tanks and other tank-role vehicles.
        Tank = "tank",
        /// Anti-infantry units.
        Antiinf = "antiinf",
        /// Anti-air units.
        Aa = "aa",
        /// Plain infantry.
        Inf = "inf",
        /// Harvester.
        Harv = "harv",
        /// MCV (expansion, rebuild, spare yard).
        Mcv = "mcv",
        /// Home guard type (Guardian GI).
        Guard = "guard",
        /// A type an operation asked for (V3, Prism, snipers, ...).
        Ask = "ask",
        /// Aircraft not asked for.
        Air = "air",
        /// Ships not asked for.
        Ship = "ship",
        /// Any other unit type.
        Unit = "unit",
    }
}

vocab! {
    /// Why the solver did not pick a candidate (DESIGN 4.4 "放弃原因").
    Reject = "rej" {
        /// Net value too low (<= 0 or below the cut).
        Low = "low",
        /// Not enough operation budget this think.
        Budget = "budget",
        /// Resources (units, cash, lines, transport) taken by better picks.
        Res = "res",
        /// Mutually exclusive with a pick (same units, target or timing).
        Excl = "excl",
        /// A prerequisite (e.g. air defence down first) not met.
        Prereq = "prereq",
        /// Waits for a timing (slowest arm's arrival).
        Timing = "timing",
        /// Family or total candidate cap.
        Cap = "cap",
        /// Hard risk rule (urgency, commitment window).
        Risk = "risk",
        /// A running operation is kept instead (hysteresis).
        Hold = "hold",
        Other = "other",
    }
}

vocab! {
    /// How an operation ended (the action result, P0-TASKS S3).
    OpRes = "res" {
        /// Objective reached.
        Done = "done",
        /// Objective failed after contact.
        Fail = "fail",
        /// Every unit lost.
        Wiped = "wiped",
        /// Retreat after contact.
        Retr = "retr",
        /// Retreat on the way, before any contact ("途中撤退").
        Rway = "rway",
        /// Ended without contact (march timeout or target gone; "无接触").
        Noc = "noc",
        /// Cancelled by the solver.
        Cancel = "cancel",
        /// Recalled by the strategic layer (urgency).
        Recall = "recall",
        /// Merged into another operation.
        Merge = "merge",
    }
}

vocab! {
    /// Detail of an operation's end.
    Why = "why" {
        Goal = "goal",
        Timeout = "timeout",
        /// Loss ratio rule (rout).
        Ratio = "ratio",
        /// Urgency at home.
        Urgent = "urgent",
        Budget = "budget",
        /// Target gone.
        Tgone = "tgone",
        /// No units left to send.
        Nounits = "nounits",
        Other = "other",
    }
}

vocab! {
    /// How an engagement's contact window ended.
    EngEnd = "end" {
        /// No contact for the gap frames.
        Gap = "gap",
        /// The operation retreated.
        Retr = "retr",
        /// Every own participant lost.
        Wiped = "wiped",
        /// No enemy left in contact (killed or gone).
        Clear = "clear",
        /// The operation ended.
        Opend = "opend",
    }
}

vocab! {
    /// Where a prediction came from (DESIGN 4.3).
    PredSrc = "src" {
        /// Rule baseline (Lanchester).
        Rule = "rule",
        /// Rule times a clamped model correction.
        Model = "model",
        /// Model correction hit the clamp.
        Clamp = "clamp",
        /// Model skipped (feature out of range or budget): rule value.
        Off = "off",
    }
}

vocab! {
    /// Feature group of an `ft` line (DESIGN 4.2), each with fixed elements
    /// ([`FeatGroup::elements`]).
    FeatGroup = "g" {
        /// Own force.
        Fo = "fo",
        /// Enemy force.
        Fe = "fe",
        /// Own hit points by capability class.
        Ho = "ho",
        /// Enemy hit points by capability class.
        He = "he",
        /// Counters (compressed: DPS weighted by the other side's armour
        /// mix) and splash.
        Cr = "cr",
        /// Range.
        Rg = "rg",
        /// Static defence and terrain.
        Df = "df",
        /// Reinforcements.
        Rf = "rf",
        /// Other.
        Ot = "ot",
        /// Think-level (`op=0`) global summary, own side (the sim-bench
        /// PROBE line's macro fields as the bot sees them).
        Go = "go",
        /// Think-level global summary, enemies together.
        Ge = "ge",
        /// Think-level strategy state.
        Gs = "gs",
        // FASTTRACK L2, appended. Think-level (every summary):
        /// Mining: ore left by the own refineries and how fast it goes.
        Gm = "gm",
        /// Expansion: free ore fields known, how far.
        Gx = "gx",
        // Production context (`ft op=0` before the production decisions of
        // a think; the latest of each group holds):
        /// Economy: cash, income, power, harvesters.
        Pe = "pe",
        /// Own buildings by role (counts), first part.
        Pb = "pb",
        /// Own buildings by role, second part, and values.
        Pc = "pc",
        /// Own units by class (values).
        Pu = "pu",
        /// Enemy units by class (values), enemy defence.
        Pn = "pn",
        /// Side, country, water, threat and raids.
        Px = "px",
        // M2 S0, appended. The global context of the decisions (`ft op=0
        // th=<snapshot>`, the th of the think that took it; an `xp` line's
        // `ctx`): raw values, the model rows quantize them (the bot's
        // feat_logic.rs, eval/features.py `CTX_FEATURES`).
        /// Context, time and money.
        Xa = "xa",
        /// Context, forces.
        Xb = "xb",
        /// Context, power, threat, strategy.
        Xc = "xc",
        /// Context, who.
        Xd = "xd",
        /// The econ model's 6 outputs on that context (output integers).
        Xe = "xe",
    }
}

/// The first `PRED_GROUPS` feature groups are the engagement predictor's
/// (a `pr` with all of them is complete); the rest are think-level.
pub const PRED_GROUPS: usize = 9;

/// Elements of each feature group, in [`FeatGroup`] order.
pub const FEAT_ELEMENTS: [&[&str]; 25] = [
    &["at", "ai", "aa", "sg", "hl", "hp", "hpin", "n"],
    &["at", "ai", "aa", "sg", "hl", "hp", "hpin", "n"],
    &["at", "ai", "aa", "sg", "hl"],
    &["at", "ai", "aa", "sg", "hl"],
    &[
        "dpo", "dpe", "dpoin", "dpein", "splo", "sple", "dnso", "dnse",
    ],
    &["r50o", "r90o", "r50e", "r90e", "inro", "inre"],
    &["dpg", "dpa", "dtg", "dta", "choke", "water", "land", "fire"],
    &["ro3", "ro6", "ro9", "re3", "re6", "re9"],
    &["veto", "vete", "mulo", "mule", "stale"],
    &["cash", "army", "armyn", "def", "base", "bldn", "harv", "air"],
    &["n", "army", "armyn", "def", "base", "bldn", "harv", "air"],
    &["lvl", "thr", "teta", "reach", "aggr", "home", "atk", "inf"],
    &["home", "f1", "f2", "f3", "inc", "dep", "empty", "nref"],
    &["nfld", "neard", "nearv", "bestd", "bestv", "rate", "trip", "exp"],
    &["cash", "inc", "commit", "pout", "pdrain", "harv", "harvw", "bank"],
    &["power", "ref", "barr", "fact", "radar", "depot", "lab", "yard"],
    &["puri", "plant", "def", "aa", "air", "navy", "defv", "base"],
    &["army", "tank", "inf", "aa", "ainf", "air", "navy", "tankpm"],
    &["inf", "veh", "air", "reach", "navy", "def", "army", "n"],
    &["side", "ctry", "water", "nreach", "lvl", "raid", "araid", "hurt"],
    &["frame", "cash", "inc", "army", "earmy", "base", "ebase", "def"],
    &["edef", "armyn", "earmyn", "harv", "eharv", "air", "eair", "pwr"],
    &["lowp", "lvl", "thr", "teta", "reach", "aggr", "homep", "atkp"],
    &["inf", "allied", "soviet", "yuri", "ctry", "nen", "prof", "doct"],
    &["e0", "e1", "e2", "e3", "e4", "e5"],
];

impl FeatGroup {
    /// The element names of this group's list.
    pub fn elements(self) -> &'static [&'static str] {
        FEAT_ELEMENTS[self as usize]
    }
}

vocab! {
    /// What a strategic decision changed.
    DecWhat = "what" {
        /// Urgency level.
        Urg = "urg",
        /// Strategy level.
        Lvl = "lvl",
        /// Profile.
        Prof = "prof",
        /// Aggression.
        Aggr = "aggr",
        /// Force allocation shares.
        Share = "share",
        Tech = "tech",
        Expand = "expand",
        Other = "other",
    }
}

vocab! {
    /// Why a strategic decision was taken.
    DecWhy = "dwhy" {
        Threat = "threat",
        Econ = "econ",
        Loss = "loss",
        Gain = "gain",
        Timer = "timer",
        /// ini setting.
        Ini = "ini",
        Other = "other",
    }
}

vocab! {
    /// Fault code of an `err` line.
    ErrCode = "code" {
        /// Order refused (`Refused`).
        Refused = "refused",
        /// Call rejected as invalid (would stop the bot).
        Invalid = "invalid",
        NotFound = "notfound",
        ReadFail = "readfail",
        /// `find` ran out of budget.
        Oob = "oob",
        /// A log record failed to format (a bug in the caller).
        Format = "format",
        /// Internal invariant broken.
        Invariant = "invariant",
        Other = "other",
    }
}

vocab! {
    /// Where a fault happened.
    ErrAt = "erat" {
        Order = "order",
        Read = "read",
        Find = "find",
        Write = "write",
        Tick = "tick",
        Init = "init",
        Event = "event",
        Log = "log",
        Other = "other",
    }
}

vocab! {
    /// Budget warning kind (DESIGN 2.8).
    BudKind = "kind" {
        /// Frame passed the soft cap (220,000).
        Soft = "soft",
        /// Frame near the measured-peak gate (350,000).
        Near = "near",
        /// Wide scan started above its start limit (about 233,000).
        Scan = "scan",
        /// Tasks deferred to later frames.
        Defer = "defer",
        /// One-time budget (`vera_init`, `on_scenario_start`) high.
        Init = "init",
    }
}

vocab! {
    /// Task of the frame scheduler.
    Task = "task" {
        Percep = "percep",
        /// Influence map.
        Infl = "infl",
        Decide = "decide",
        Prod = "prod",
        Ore = "ore",
        Orders = "orders",
        Log = "log",
        Other = "other",
    }
}

// ----------------------------------------------------------------- records

record! {
    /// `hi`: once, in `on_scenario_start`: the seat and the log settings.
    Hi = "hi", class::CORE;
    /// House index (`SeatHouse` without the reference bits).
    house: u16,
    /// Claimed `ControlDomains` mask.
    mask: u16,
    /// This writer's class mask.
    diag: u16,
    /// Contact gap frames of the engagement windows.
    cgap: u16,
    /// Lines per frame of this writer.
    cap: u16,
    /// Build id (first 8 hex digits of the source commit or wasm digest).
    build: Hex32,
}

record! {
    /// `dec`: a strategic decision changed a setting.
    Decision = "dec", class::DECIDE;
    what: DecWhat,
    from: Option<i32>,
    to: Option<i32>,
    why: Option<DecWhy>,
}

record! {
    /// `tk`: one run of the tactic solver ("行动思考").
    Think = "tk", class::DECIDE;
    /// Think id.
    th: u16,
    /// Candidates generated.
    cand: u16,
    /// Candidates after the formula prefilter (the ones scored in full).
    pre: u16,
    /// Candidates picked (new operations).
    pick: u16,
    /// Running operations kept.
    keep: u16,
    /// Self-metered operations of this think (host formula).
    cost: u32,
}

record! {
    /// `cd`: one scored candidate of a think (only the prefiltered ones).
    Candidate = "cd", class::DECIDE;
    th: u16,
    /// Rank by net value, from 1.
    k: u16,
    fam: Fam,
    tgt: Option<Cell>,
    /// Net value (DESIGN 3.2), after the model correction.
    net: i32,
    /// Model correction of the net value; `-` without a model.
    adj: Option<i32>,
    /// Success probability.
    ps: Permille,
    /// Predicted own loss value.
    lo: u32,
    /// Predicted duration, frames.
    dur: u16,
    /// Picked.
    sel: bool,
    /// Why not picked; `-` when picked.
    rej: Option<Reject>,
}

record! {
    /// `cx`: the force and the target of a candidate (`cd` with the same
    /// `th` and `k`; it may be written some frames after it): model inputs
    /// beside the rule's score.
    CandForce = "cx", class::DECIDE;
    th: u16,
    k: u16,
    act: Act,
    /// Own units of the candidate's force.
    n: u16,
    /// Their value (credits).
    val: u32,
    /// The family's value budget this think (0: none).
    bud: u32,
    /// The family's bid priority (percent).
    pri: i32,
    /// Frames to the target; `-` without one.
    eta: Option<u16>,
    /// Enemy static defence value near the target.
    def: u32,
    /// Enemy unit value near the target.
    en: u32,
}

record! {
    /// `xp`: how a decision's choice was drawn (M2 S0, exploration and
    /// propensity): one line per decision (`tk` with the same `th`), after
    /// the feasibility mask and the budget arbitration.
    Explore = "xp", class::LEARN;
    /// The decision's think id.
    th: u16,
    fam: Fam,
    /// The chosen candidate's `k` in the decision's candidate list (from 1).
    k: u16,
    /// Candidates left by the feasibility mask.
    n: u16,
    /// Drawn by exploration (else the rule's or the model's choice).
    ex: bool,
    /// ln of the behaviour policy's probability of the choice, times 1000,
    /// rounded (<= 0).
    lp: i32,
    /// The context snapshot it used: the `th` of its `ft op=0 g=xa..xd`.
    ctx: u16,
    /// Behaviour probabilities of candidates `k` = 1..=min(n, 8), in
    /// 1/[`PROB_ONE`].
    p: Probs,
}

record! {
    /// `oo`: an operation starts.
    OpOpen = "oo", class::CORE;
    /// Operation id.
    op: u16,
    /// The think that picked it; `-` for operations outside the solver.
    th: Option<u16>,
    fam: Fam,
    tgt: Option<Cell>,
    /// Own units.
    n: u16,
    /// Own value (credits).
    val: u32,
    /// Predicted frames to the target.
    eta: Option<u16>,
}

record! {
    /// `oc`: an operation ends: the action result line.
    OpClose = "oc", class::CORE;
    op: u16,
    res: OpRes,
    /// Frames since `oo`.
    dur: u32,
    /// Engagements (contact windows) it had.
    eng: u16,
    /// Contact frames over all its engagements.
    ctc: u32,
    /// Own lost value.
    lo: u32,
    /// Enemy value it killed.
    ko: u32,
    /// Own units lost.
    lc: u16,
    /// Enemy objects killed.
    kc: u16,
    /// Objective completion; `-` when the family has none.
    goal: Option<Permille>,
    why: Option<Why>,
}

record! {
    /// `pr`: an engagement prediction for an operation (at its launch, and
    /// optionally at later thinks).
    Prediction = "pr", class::LEARN;
    op: u16,
    th: Option<u16>,
    src: PredSrc,
    /// Contact probability within the label horizon.
    pc: Permille,
    /// Own loss ratio given contact (lost value / committed value).
    lo: Permille,
    /// Enemy loss ratio given contact (killed / enemy value in contact).
    ko: Permille,
    /// Predicted contact duration, frames.
    dur: u16,
    /// Rule baseline own loss ratio.
    blo: Permille,
    /// Rule baseline enemy loss ratio.
    bko: Permille,
}

record! {
    /// `ft`: one feature group of a prediction (DESIGN 4.2).
    Features = "ft", class::LEARN;
    op: u16,
    th: Option<u16>,
    g: FeatGroup,
    /// The group's elements in [`FeatGroup::elements`] order.
    v: List,
}

record! {
    /// `eo`: an engagement opens: first contact of a window.
    EngOpen = "eo", class::CORE;
    /// Engagement id.
    eng: u16,
    op: u16,
    /// Own participants.
    n: u16,
    /// Own participants' value.
    val: u32,
    /// Enemy objects in contact.
    en: u16,
    /// Enemy value in contact.
    ev: u32,
    /// Where (participants' centroid).
    at: Option<Cell>,
    /// Participants hash ([`Who`]).
    who: Hex32,
}

record! {
    /// `ec`: an engagement closes.
    EngClose = "ec", class::CORE;
    eng: u16,
    op: u16,
    end: EngEnd,
    /// Frames from the first to the last contact sample.
    dur: u32,
    /// Contact frames (contact samples times the sample stride).
    ctc: u32,
    lo: u32,
    ko: u32,
    lc: u16,
    kc: u16,
    /// Own units that joined after the open.
    join: u16,
    /// Their value (credits): with `eo val=` the denominator of the own
    /// loss ratio.
    jval: u32,
}

record! {
    /// `err`: a fault the bot saw and survived.
    Fault = "err", class::CORE;
    code: ErrCode,
    at: ErrAt,
    a: Option<i32>,
    b: Option<i32>,
}

record! {
    /// `bud`: a budget warning (DESIGN 2.8).
    Budget = "bud", class::CORE;
    kind: BudKind,
    /// Self-metered operations so far this frame (or call).
    used: u32,
    /// The limit it is compared with.
    lim: u32,
    task: Task,
    /// Tasks deferred (or 0).
    n: u16,
}

record! {
    /// `gap`: lines this writer dropped to keep its per-frame budget.
    Gap = "gap", class::CORE;
    lost: u32,
    /// First frame with a dropped line.
    from: u32,
    /// Last frame with a dropped line.
    to: u32,
}

/// The whole schema, in the order of the documentation (later additions
/// at the end).
pub static RECORDS: [&RecSpec; 15] = [
    &Hi::SPEC,
    &Decision::SPEC,
    &Think::SPEC,
    &Candidate::SPEC,
    &OpOpen::SPEC,
    &OpClose::SPEC,
    &Prediction::SPEC,
    &Features::SPEC,
    &EngOpen::SPEC,
    &EngClose::SPEC,
    &Fault::SPEC,
    &Budget::SPEC,
    &Gap::SPEC,
    // Appended (FASTTRACK D1): the indices above (`err code=format a=`)
    // stay.
    &CandForce::SPEC,
    // M2 S0.
    &Explore::SPEC,
];

/// Every vocabulary, for the schema file.
pub static VOCABS: [&Vocab; 14] = [
    &Fam::VOCAB,
    &Reject::VOCAB,
    &OpRes::VOCAB,
    &Why::VOCAB,
    &EngEnd::VOCAB,
    &PredSrc::VOCAB,
    &FeatGroup::VOCAB,
    &DecWhat::VOCAB,
    &DecWhy::VOCAB,
    &ErrCode::VOCAB,
    &ErrAt::VOCAB,
    &BudKind::VOCAB,
    &Task::VOCAB,
    &Act::VOCAB,
];

/// The schema entry for `tag`.
pub fn spec(tag: &str) -> Option<&'static RecSpec> {
    RECORDS.iter().copied().find(|s| s.tag == tag)
}

// -------------------------------------------------------------- formatting

/// A formatted line body.
#[derive(Clone, Copy)]
pub struct Line {
    buf: [u8; MAX_LINE],
    len: usize,
}

impl Line {
    const fn new() -> Self {
        Self {
            buf: [0; MAX_LINE],
            len: 0,
        }
    }

    pub fn as_str(&self) -> &str {
        // Only ASCII is ever written.
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn push(&mut self, bytes: &[u8]) -> Result<(), LineError> {
        let end = self.len + bytes.len();
        if end > MAX_LINE {
            return Err(LineError::TooLong);
        }
        self.buf[self.len..end].copy_from_slice(bytes);
        self.len = end;
        Ok(())
    }

    fn push_u64(&mut self, mut v: u64) -> Result<(), LineError> {
        let mut digits = [0u8; 20];
        let mut at = digits.len();
        loop {
            at -= 1;
            digits[at] = b'0' + (v % 10) as u8;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        self.push(&digits[at..])
    }

    fn push_i64(&mut self, v: i64) -> Result<(), LineError> {
        if v < 0 {
            self.push(b"-")?;
        }
        self.push_u64(v.unsigned_abs())
    }

    fn push_hex(&mut self, v: u32) -> Result<(), LineError> {
        let mut digits = [0u8; 8];
        for (i, d) in digits.iter_mut().enumerate() {
            let nibble = (v >> (28 - 4 * i)) & 0xf;
            *d = b"0123456789abcdef"[nibble as usize];
        }
        self.push(&digits)
    }
}

impl core::fmt::Debug for Line {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

fn int_range(ty: Ty) -> Option<(i64, i64)> {
    match ty {
        Ty::N => Some((0, 65535)),
        Ty::U | Ty::Hex => Some((0, u32::MAX as i64)),
        Ty::I => Some((i32::MIN as i64, i32::MAX as i64)),
        Ty::Pm => Some((0, 1000)),
        Ty::B => Some((0, 1)),
        Ty::Pt | Ty::Tok(_) | Ty::List | Ty::Probs => None,
    }
}

/// Checks `vals` against `spec` (types, ranges, absent values, feature
/// list lengths).
fn check(spec: &RecSpec, vals: &[Val]) -> Result<(), LineError> {
    if vals.len() != spec.fields.len() {
        return Err(LineError::Count);
    }
    for (i, (f, v)) in spec.fields.iter().zip(vals).enumerate() {
        let at = i as u8;
        let ok = match (*v, f.ty) {
            (Val::Absent, _) => {
                if f.opt {
                    true
                } else {
                    return Err(LineError::Absent(at));
                }
            }
            (Val::Int(n), ty) => int_range(ty).is_some_and(|(lo, hi)| (lo..=hi).contains(&n)),
            (Val::Pt(_), Ty::Pt) => true,
            (Val::Tok(w), Ty::Tok(vocab)) => usize::from(w) < vocab.words.len(),
            (Val::List(l), Ty::List) => (1..=LIST_MAX).contains(&usize::from(l.len)),
            (Val::List(l), Ty::Probs) => {
                (1..=LIST_MAX).contains(&usize::from(l.len))
                    && l.as_slice().iter().all(|p| (0..=PROB_ONE).contains(p))
            }
            _ => false,
        };
        if !ok {
            return Err(LineError::Value(at));
        }
    }
    // A feature line's list has exactly its group's elements.
    if let (Some(g), Some(v)) = (spec.field("g"), spec.field("v"))
        && let (Val::Tok(group), Val::List(list)) = (vals[g], vals[v])
        && FEAT_ELEMENTS
            .get(usize::from(group))
            .is_none_or(|e| e.len() != usize::from(list.len))
    {
        return Err(LineError::ListLen(v as u8));
    }
    Ok(())
}

/// The line of record `spec` with sequence `q`, frame `t` and `vals`.
pub fn format_vals(spec: &RecSpec, q: u16, t: u32, vals: &[Val]) -> Result<Line, LineError> {
    check(spec, vals)?;
    let mut line = Line::new();
    line.push(TAG.as_bytes())?;
    line.push(b" ")?;
    line.push(spec.tag.as_bytes())?;
    line.push(b" q=")?;
    line.push_u64(u64::from(q))?;
    line.push(b" t=")?;
    line.push_u64(u64::from(t))?;
    for (f, v) in spec.fields.iter().zip(vals) {
        line.push(b" ")?;
        line.push(f.name.as_bytes())?;
        line.push(b"=")?;
        match (*v, f.ty) {
            (Val::Absent, _) => line.push(b"-")?,
            (Val::Int(n), Ty::Hex) => line.push_hex(n as u32)?,
            (Val::Int(n), _) => line.push_i64(n)?,
            (Val::Pt(c), _) => {
                line.push_u64(u64::from(c.x))?;
                line.push(b",")?;
                line.push_u64(u64::from(c.y))?;
            }
            (Val::Tok(w), Ty::Tok(vocab)) => line.push(vocab.words[usize::from(w)].as_bytes())?,
            (Val::Tok(_), _) => return Err(LineError::Text),
            (Val::List(l), _) => {
                for (i, x) in l.as_slice().iter().enumerate() {
                    if i > 0 {
                        line.push(b",")?;
                    }
                    line.push_i64(i64::from(*x))?;
                }
            }
        }
    }
    Ok(line)
}

/// The line of `rec` with sequence `q` and frame `t`.
pub fn format<R: Record>(q: u16, t: u32, rec: &R) -> Result<Line, LineError> {
    format_vals(&R::SPEC, q, t, rec.vals().as_slice())
}

// ----------------------------------------------------------------- parsing

/// A parsed structured line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parsed {
    pub spec: &'static RecSpec,
    pub q: u16,
    pub t: u32,
    pub vals: Vals,
}

impl Parsed {
    /// The value of field `name`.
    pub fn get(&self, name: &str) -> Option<Val> {
        self.spec.field(name).map(|i| self.vals.as_slice()[i])
    }

    /// The line again (equal to the parsed text: the format is canonical).
    pub fn format(&self) -> Result<Line, LineError> {
        format_vals(self.spec, self.q, self.t, self.vals.as_slice())
    }
}

/// Canonical unsigned decimal (no sign, no leading zero) up to `max`.
fn parse_uint(s: &str, max: u64) -> Option<u64> {
    let b = s.as_bytes();
    if b.is_empty() || b.len() > 20 || (b.len() > 1 && b[0] == b'0') {
        return None;
    }
    let mut v: u64 = 0;
    for &c in b {
        if !c.is_ascii_digit() {
            return None;
        }
        v = v.checked_mul(10)?.checked_add(u64::from(c - b'0'))?;
    }
    (v <= max).then_some(v)
}

/// Canonical signed decimal in i32 (no `+`, no `-0`).
fn parse_i32(s: &str) -> Option<i32> {
    match s.strip_prefix('-') {
        Some(rest) => {
            let m = parse_uint(rest, 1 << 31)?;
            if m == 0 {
                return None;
            }
            i32::try_from(-(m as i64)).ok()
        }
        None => parse_uint(s, i32::MAX as u64).map(|v| v as i32),
    }
}

fn parse_val(text: &str, ty: Ty) -> Option<Val> {
    match ty {
        Ty::Hex => {
            let b = text.as_bytes();
            if b.len() != 8 || !b.iter().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) {
                return None;
            }
            u32::from_str_radix(text, 16)
                .ok()
                .map(|v| Val::Int(i64::from(v)))
        }
        Ty::I => parse_i32(text).map(|v| Val::Int(i64::from(v))),
        Ty::N | Ty::U | Ty::Pm | Ty::B => {
            let (_, hi) = int_range(ty)?;
            parse_uint(text, hi as u64).map(|v| Val::Int(v as i64))
        }
        Ty::Pt => {
            let (x, y) = text.split_once(',')?;
            Some(Val::Pt(Cell {
                x: parse_uint(x, 65535)? as u16,
                y: parse_uint(y, 65535)? as u16,
            }))
        }
        Ty::Tok(vocab) => vocab.index(text).map(Val::Tok),
        Ty::List => {
            let mut v = [0i32; LIST_MAX];
            let mut n = 0;
            for part in text.split(',') {
                if n == LIST_MAX {
                    return None;
                }
                v[n] = parse_i32(part)?;
                n += 1;
            }
            List::new(&v[..n]).map(Val::List)
        }
        Ty::Probs => match parse_val(text, Ty::List)? {
            Val::List(l) => Probs::new(l.as_slice()).map(|p| Val::List(p.0)),
            _ => None,
        },
    }
}

/// Parses a line body (without the engine's `<file> (seat N): ` prefix).
pub fn parse(body: &str) -> Result<Parsed, LineError> {
    if body.len() > MAX_LINE {
        return Err(LineError::TooLong);
    }
    if !body.bytes().all(|c| (0x20..0x7f).contains(&c)) {
        return Err(LineError::Text);
    }
    let mut words = body.split(' ');
    if words.next() != Some(TAG) {
        return Err(LineError::Tag);
    }
    let spec = words.next().and_then(spec).ok_or(LineError::Rec)?;
    let q = words
        .next()
        .and_then(|w| w.strip_prefix("q="))
        .and_then(|v| parse_uint(v, 65535))
        .ok_or(LineError::Header)? as u16;
    let t = words
        .next()
        .and_then(|w| w.strip_prefix("t="))
        .and_then(|v| parse_uint(v, u64::from(u32::MAX)))
        .ok_or(LineError::Header)? as u32;
    let mut vals = Vals::new();
    for (i, f) in spec.fields.iter().enumerate() {
        let at = i as u8;
        let word = words.next().ok_or(LineError::Count)?;
        if word.is_empty() {
            return Err(LineError::Text);
        }
        let value = word
            .strip_prefix(f.name)
            .and_then(|rest| rest.strip_prefix('='))
            .ok_or(LineError::Name(at))?;
        let val = if value == "-" {
            if !f.opt {
                return Err(LineError::Absent(at));
            }
            Val::Absent
        } else {
            parse_val(value, f.ty).ok_or(LineError::Value(at))?
        };
        vals.push(val);
    }
    match words.next() {
        None => {}
        Some("") => return Err(LineError::Text),
        Some(_) => return Err(LineError::Count),
    }
    check(spec, vals.as_slice())?;
    Ok(Parsed { spec, q, t, vals })
}

// ------------------------------------------------------------------ writer

/// What [`Writer::emit`] did with a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Emit {
    Sent,
    /// Class not in the mask: nothing written, no sequence number used.
    Off,
    /// Per-frame budget full: counted for the next `gap` line.
    Dropped,
}

/// Numbers and sends structured lines within a per-frame budget.
///
/// Sequence numbers `q` count the lines sent (wrapping at 65536), so a jump
/// in `q` is a line lost after the bot sent it (the engine's 256-line
/// buffer overflowed). Lines the writer itself drops do not use a number;
/// it reports them in a `gap` line before the next line it sends, or at
/// [`Writer::flush`]. `gap` lines are sent whatever the mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Writer {
    mask: u8,
    cap: u16,
    q: u16,
    frame: u32,
    used: u16,
    lost: u32,
    lost_from: u32,
    lost_to: u32,
}

impl Writer {
    /// A writer sending classes `mask` (see [`class`]), at most `cap` lines
    /// a frame, clamped to 2 (room for a `gap` line and one more) ..=
    /// [`ENGINE_LOG_KEPT`].
    pub const fn new(mask: u8, cap: u16) -> Self {
        Self {
            mask,
            cap: if cap < 2 {
                2
            } else if cap > ENGINE_LOG_KEPT {
                ENGINE_LOG_KEPT
            } else {
                cap
            },
            q: 0,
            frame: 0,
            used: 0,
            lost: 0,
            lost_from: 0,
            lost_to: 0,
        }
    }

    pub fn mask(&self) -> u8 {
        self.mask
    }

    pub fn cap(&self) -> u16 {
        self.cap
    }

    /// Whether records of `class` are sent: test it before computing an
    /// expensive record.
    pub fn enabled(&self, class: u8) -> bool {
        self.mask & class != 0
    }

    /// The next sequence number.
    pub fn seq(&self) -> u16 {
        self.q
    }

    /// Lines dropped and not reported yet.
    pub fn pending_lost(&self) -> u32 {
        self.lost
    }

    fn roll(&mut self, frame: u32) {
        if frame != self.frame {
            self.frame = frame;
            self.used = 0;
        }
    }

    fn send(&mut self, line: &Line, sink: &mut impl FnMut(&str)) {
        sink(line.as_str());
        self.q = self.q.wrapping_add(1);
        self.used = self.used.saturating_add(1);
    }

    fn send_gap(&mut self, frame: u32, sink: &mut impl FnMut(&str)) {
        let gap = Gap {
            lost: self.lost,
            from: self.lost_from,
            to: self.lost_to,
        };
        if let Ok(line) = format(self.q, frame, &gap) {
            self.send(&line, sink);
        }
        self.lost = 0;
    }

    /// Sends the pending `gap` line, if any and if the frame has room. Call
    /// it once a frame (first thing in `on_frame`), so a gap is reported
    /// even when nothing else is logged.
    pub fn flush(&mut self, frame: u32, sink: &mut impl FnMut(&str)) {
        self.roll(frame);
        if self.lost > 0 && self.used < self.cap {
            self.send_gap(frame, sink);
        }
    }

    /// Formats `rec` for frame `frame` and passes it to `sink` (the SDK's
    /// `log` in the wasm shell).
    pub fn emit<R: Record>(&mut self, frame: u32, rec: &R, sink: &mut impl FnMut(&str)) -> Emit {
        if !self.enabled(R::SPEC.class) {
            return Emit::Off;
        }
        self.roll(frame);
        let need = if self.lost > 0 { 2 } else { 1 };
        if self.used + need > self.cap {
            if self.lost == 0 {
                self.lost_from = frame;
            }
            self.lost = self.lost.saturating_add(1);
            self.lost_to = frame;
            return Emit::Dropped;
        }
        if self.lost > 0 {
            self.send_gap(frame, sink);
        }
        match format(self.q, frame, rec) {
            Ok(line) => self.send(&line, sink),
            Err(error) => {
                // The caller passed an out-of-range value: say which.
                let rec = RECORDS.iter().position(|s| s.tag == R::SPEC.tag);
                let field = match error {
                    LineError::Name(i)
                    | LineError::Value(i)
                    | LineError::Absent(i)
                    | LineError::ListLen(i) => Some(i32::from(i)),
                    _ => None,
                };
                let fault = Fault {
                    code: ErrCode::Format,
                    at: ErrAt::Log,
                    a: rec.map(|r| r as i32),
                    b: field,
                };
                if let Ok(line) = format(self.q, frame, &fault) {
                    self.send(&line, sink);
                }
            }
        }
        Emit::Sent
    }
}

// ------------------------------------------------------------- engagements

/// What one contact sample did to a [`ContactWindow`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// No contact and no window open (or still within the gap).
    Quiet,
    /// First contact: log `eo`.
    Opened,
    /// Contact in an open window.
    Continued,
    /// The window closed: log `ec` with these.
    Closed(Closed),
    /// Contact again, but more than `gap` frames after the last contact
    /// (sparse samples): the old window closed (log its `ec`) and a new one
    /// opened at this sample (log `eo`).
    Reopened(Closed),
}

/// A closed window's times.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Closed {
    /// Frame of the first contact sample.
    pub opened: u32,
    /// Frame of the last contact sample.
    pub last: u32,
    /// `last - opened` (0 if that would be negative).
    pub dur: u32,
    /// Contact samples times their strides.
    pub ctc: u32,
}

/// One operation's contact window (the engagement de-duplication rule,
/// DESIGN 4.4): an engagement is one operation's continuous contact; a
/// break of at most `gap` frames since the last contact does not split it,
/// a longer one does, whether the next sample has contact or not. A window
/// closed by [`ContactWindow::close`] (retreat, wipe-out, no enemy left,
/// operation end) is over: the next contact opens a new engagement.
/// Sample once per tactics pass with whether any of the operation's units
/// is in contact (it took damage from, or has an enemy object within
/// weapon range of, one of them).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContactWindow {
    open: bool,
    opened: u32,
    last: u32,
    ctc: u32,
}

impl ContactWindow {
    pub const fn new() -> Self {
        Self {
            open: false,
            opened: 0,
            last: 0,
            ctc: 0,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Frame of the open window's first contact.
    pub fn opened(&self) -> Option<u32> {
        self.open.then_some(self.opened)
    }

    /// One sample at `frame`, `stride` frames after the previous one.
    pub fn sample(&mut self, frame: u32, contact: bool, stride: u32, gap: u32) -> Step {
        match (self.open, contact) {
            (false, true) => {
                *self = Self {
                    open: true,
                    opened: frame,
                    last: frame,
                    ctc: stride,
                };
                Step::Opened
            }
            (true, true) if frame.saturating_sub(self.last) > gap => {
                let old = self.close();
                *self = Self {
                    open: true,
                    opened: frame,
                    last: frame,
                    ctc: stride,
                };
                Step::Reopened(old.unwrap_or(Closed {
                    opened: frame,
                    last: frame,
                    dur: 0,
                    ctc: 0,
                }))
            }
            (true, true) => {
                self.last = frame;
                self.ctc = self.ctc.saturating_add(stride);
                Step::Continued
            }
            (true, false) if frame.saturating_sub(self.last) > gap => {
                Step::Closed(self.close().unwrap_or(Closed {
                    opened: frame,
                    last: frame,
                    dur: 0,
                    ctc: 0,
                }))
            }
            _ => Step::Quiet,
        }
    }

    /// Closes the window now (retreat, wipe-out, operation end), if open.
    pub fn close(&mut self) -> Option<Closed> {
        if !self.open {
            return None;
        }
        self.open = false;
        Some(Closed {
            opened: self.opened,
            last: self.last,
            dur: self.last.saturating_sub(self.opened),
            ctc: self.ctc,
        })
    }
}

/// Participants hash of an engagement (`eo who=`): order-independent, so
/// the caller hashes its units in any order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Who(u64);

impl Who {
    pub const fn new() -> Self {
        Self(0)
    }

    /// Adds one participant (its object reference).
    pub fn with(self, handle: i64) -> Self {
        // splitmix64 finaliser, then a commutative sum.
        let mut z = (handle as u64).wrapping_add(0x9e37_79b9_7f4a_7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        Self(self.0.wrapping_add(z))
    }

    pub fn value(self) -> Hex32 {
        Hex32((self.0 ^ (self.0 >> 32)) as u32)
    }
}

// ------------------------------------------------------------------ schema

/// The schema file (`docs/log-format.schema.tsv`) the Python parser loads:
/// written through `out`, one call per piece.
pub fn write_schema(out: &mut impl FnMut(&str)) {
    fn num(out: &mut impl FnMut(&str), v: u64) {
        let mut line = Line::new();
        let _ = line.push_u64(v);
        out(line.as_str());
    }
    out("# StateCraft bot log schema. Generated from crates/core/src/botlog.rs by its test\n");
    out(
        "# schema_file_is_current (BOTLOG_BLESS=1 cargo test -p statecraft-core botlog); do not edit.\n",
    );
    out("# Read by eval/botlog.py. Spec: docs/log-format.md.\n");
    out("version\t");
    out(TAG);
    out("\n");
    for (name, v) in [
        ("max_line", MAX_LINE as u64),
        ("list_max", LIST_MAX as u64),
        ("engine_log_kept", u64::from(ENGINE_LOG_KEPT)),
        ("lines_per_frame", u64::from(DEFAULT_LINES_PER_FRAME)),
        ("contact_gap", u64::from(CONTACT_GAP_FRAMES)),
        ("label_horizon", u64::from(LABEL_HORIZON_FRAMES)),
        ("pred_groups", PRED_GROUPS as u64),
    ] {
        out("const\t");
        out(name);
        out("\t");
        num(out, v);
        out("\n");
    }
    for (name, bit) in class::NAMES {
        out("class\t");
        out(name);
        out("\t");
        num(out, u64::from(bit));
        out("\n");
    }
    out("common\tq:n t:u\n");
    for spec in RECORDS {
        out("rec\t");
        out(spec.tag);
        out("\t");
        let class = class::NAMES
            .iter()
            .find(|(_, bit)| *bit == spec.class)
            .map_or("?", |(name, _)| name);
        out(class);
        out("\t");
        for (i, f) in spec.fields.iter().enumerate() {
            if i > 0 {
                out(" ");
            }
            out(f.name);
            out(":");
            out(f.ty.code());
            if let Ty::Tok(vocab) = f.ty {
                out("/");
                out(vocab.name);
            }
            if f.opt {
                out("?");
            }
        }
        out("\n");
    }
    for vocab in VOCABS {
        out("vocab\t");
        out(vocab.name);
        out("\t");
        for (i, w) in vocab.words.iter().enumerate() {
            if i > 0 {
                out(" ");
            }
            out(w);
        }
        out("\n");
    }
    for (i, elements) in FEAT_ELEMENTS.iter().enumerate() {
        out("group\t");
        out(FeatGroup::VOCAB.words[i]);
        out("\t");
        for (j, e) in elements.iter().enumerate() {
            if j > 0 {
                out(" ");
            }
            out(e);
        }
        out("\n");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line<R: Record>(q: u16, t: u32, rec: &R) -> String {
        format(q, t, rec).unwrap().as_str().to_owned()
    }

    fn roundtrip(text: &str) {
        let parsed = parse(text).unwrap_or_else(|e| panic!("{text}: {e:?}"));
        assert_eq!(parsed.format().unwrap().as_str(), text);
    }

    fn eng_close() -> EngClose {
        EngClose {
            eng: 7,
            op: 3,
            end: EngEnd::Gap,
            dur: 240,
            ctc: 195,
            lo: 1800,
            ko: 4200,
            lc: 2,
            kc: 5,
            join: 1,
            jval: 900,
        }
    }

    #[test]
    fn records_format_in_schema_order() {
        assert_eq!(
            line(12, 3000, &eng_close()),
            "SC1 ec q=12 t=3000 eng=7 op=3 end=gap dur=240 ctc=195 lo=1800 ko=4200 lc=2 kc=5 join=1 jval=900"
        );
        let cand = Candidate {
            th: 4,
            k: 2,
            fam: Fam::Harass,
            tgt: None,
            net: -35,
            adj: None,
            ps: Permille(410),
            lo: 600,
            dur: 450,
            sel: false,
            rej: Some(Reject::Res),
        };
        assert_eq!(
            line(0, 1500, &cand),
            "SC1 cd q=0 t=1500 th=4 k=2 fam=harass tgt=- net=-35 adj=- ps=410 lo=600 dur=450 sel=0 rej=res"
        );
        let hi = Hi {
            house: 3,
            mask: 15,
            diag: 7,
            cgap: 90,
            cap: 32,
            build: Hex32(0x0572_e942),
        };
        assert_eq!(
            line(0, 0, &hi),
            "SC1 hi q=0 t=0 house=3 mask=15 diag=7 cgap=90 cap=32 build=0572e942"
        );
    }

    #[test]
    fn worst_case_lines_fit() {
        for spec in RECORDS {
            assert!(spec.fields.len() <= MAX_FIELDS, "{}", spec.tag);
            assert!(
                spec.max_len() <= MAX_LINE,
                "{} can reach {} bytes",
                spec.tag,
                spec.max_len()
            );
            // The widest values really make a line of max_len bytes.
            let mut vals = Vals::new();
            for f in spec.fields {
                vals.push(match f.ty {
                    Ty::N | Ty::U | Ty::Pm | Ty::B | Ty::Hex => {
                        Val::Int(int_range(f.ty).unwrap().1)
                    }
                    Ty::I => Val::Int(i64::from(i32::MIN)),
                    Ty::Pt => Val::Pt(Cell { x: 65535, y: 65535 }),
                    Ty::Tok(vocab) => Val::Tok(vocab.index(longest(vocab)).unwrap()),
                    Ty::List => Val::List(List::new(&[i32::MIN; LIST_MAX]).unwrap()),
                    Ty::Probs => Val::List(List::new(&[PROB_ONE; LIST_MAX]).unwrap()),
                });
            }
            if spec.tag == "ft" {
                // The longest list belongs to an 8-element group.
                let g = spec.field("g").unwrap();
                vals.v[g] = Val::Tok(FeatGroup::Fo as u8);
            }
            let text = format_vals(spec, 65535, u32::MAX, vals.as_slice()).unwrap();
            // (Every group word has 2 letters, so `fo` is as wide as any.)
            assert_eq!(text.len(), spec.max_len(), "{}", spec.tag);
            roundtrip(text.as_str());
        }
    }

    fn longest(vocab: &Vocab) -> &'static str {
        vocab.words.iter().copied().max_by_key(|w| w.len()).unwrap()
    }

    #[test]
    fn samples_round_trip() {
        let samples = include_str!("../../../docs/log-format.samples.txt");
        let mut n = 0;
        for text in samples.lines() {
            if text.is_empty() || text.starts_with('#') {
                continue;
            }
            roundtrip(text);
            n += 1;
        }
        // Every record type has a sample.
        for spec in RECORDS {
            let tag = [TAG, " ", spec.tag, " "].concat();
            assert!(
                samples.lines().any(|l| l.starts_with(&tag)),
                "no sample of {}",
                spec.tag
            );
        }
        assert!(n >= RECORDS.len());
    }

    #[test]
    fn parse_reads_values() {
        let p =
            parse("SC1 eo q=9 t=2985 eng=7 op=3 n=6 val=5400 en=4 ev=3600 at=81,64 who=9f0c11a2")
                .unwrap();
        assert_eq!(p.spec.tag, "eo");
        assert_eq!((p.q, p.t), (9, 2985));
        assert_eq!(p.get("val"), Some(Val::Int(5400)));
        assert_eq!(p.get("at"), Some(Val::Pt(Cell { x: 81, y: 64 })));
        assert_eq!(p.get("who"), Some(Val::Int(0x9f0c_11a2)));
        assert_eq!(p.get("nope"), None);
    }

    #[test]
    fn parse_rejects_what_is_not_canonical() {
        let ok = "SC1 gap q=1 t=10 lost=3 from=8 to=9";
        assert!(parse(ok).is_ok());
        let cases: &[(&str, LineError)] = &[
            ("SC2 gap q=1 t=10 lost=3 from=8 to=9", LineError::Tag),
            ("SC1 zz q=1 t=10", LineError::Rec),
            ("SC1 gap t=10 q=1 lost=3 from=8 to=9", LineError::Header),
            ("SC1 gap q=65536 t=10 lost=3 from=8 to=9", LineError::Header),
            ("SC1 gap q=1 t=10 from=8 lost=3 to=9", LineError::Name(0)),
            ("SC1 gap q=1 t=10 lost=03 from=8 to=9", LineError::Value(0)),
            ("SC1 gap q=1 t=10 lost=- from=8 to=9", LineError::Absent(0)),
            ("SC1 gap q=1 t=10 lost=3 from=8", LineError::Count),
            ("SC1 gap q=1 t=10 lost=3 from=8 to=9 x=1", LineError::Count),
            ("SC1 gap q=1 t=10 lost=3 from=8 to=9 ", LineError::Text),
            ("SC1 gap q=1 t=10 lost=3  from=8 to=9", LineError::Text),
            ("SC1 gap q=1 t=10 lost=3 from=8 to=9\n", LineError::Text),
            (
                "SC1 dec q=1 t=10 what=urg from=-0 to=2 why=threat",
                LineError::Value(1),
            ),
            (
                "SC1 dec q=1 t=10 what=urgent from=1 to=2 why=threat",
                LineError::Value(0),
            ),
            (
                "SC1 pr q=1 t=10 op=1 th=- src=rule pc=1001 lo=0 ko=0 dur=0 blo=0 bko=0",
                LineError::Value(3),
            ),
            (
                "SC1 eo q=1 t=10 eng=1 op=1 n=1 val=1 en=1 ev=1 at=- who=9F0C11A2",
                LineError::Value(7),
            ),
            (
                "SC1 ft q=1 t=10 op=1 th=- g=ot v=1,2,3",
                LineError::ListLen(3),
            ),
            (
                "SC1 ft q=1 t=10 op=1 th=- g=fo v=1,2,3,4,5,6,7,8,9",
                LineError::Value(3),
            ),
        ];
        for (text, error) in cases {
            assert_eq!(parse(text).map(|p| p.spec.tag), Err(*error), "{text}");
        }
        let long = ["SC1 gap q=1 t=10 lost=3 from=8 to=9", &" ".repeat(MAX_LINE)].concat();
        assert_eq!(parse(&long).map(|_| ()), Err(LineError::TooLong));
    }

    #[test]
    fn format_checks_ranges() {
        let pred = Prediction {
            op: 1,
            th: None,
            src: PredSrc::Rule,
            pc: Permille(1001),
            lo: Permille(0),
            ko: Permille(0),
            dur: 0,
            blo: Permille(0),
            bko: Permille(0),
        };
        assert_eq!(format(0, 0, &pred).map(|_| ()), Err(LineError::Value(3)));
        let ft = Features {
            op: 1,
            th: Some(2),
            g: FeatGroup::Rg,
            v: List::new(&[1, 2, 3]).unwrap(),
        };
        assert_eq!(format(0, 0, &ft).map(|_| ()), Err(LineError::ListLen(3)));
        assert!(List::new(&[]).is_none());
        assert!(List::new(&[0; LIST_MAX + 1]).is_none());
    }

    /// M2 S0 `xp`: the widest line (every value at its widest, eight
    /// probabilities of 1) fits, and the probabilities are checked.
    #[test]
    fn explore_line() {
        let xp = Explore {
            th: 65535,
            fam: Fam::Waypoint,
            k: 65535,
            n: 65535,
            ex: true,
            lp: i32::MIN,
            ctx: 65535,
            p: Probs::new(&[PROB_ONE; LIST_MAX]).unwrap(),
        };
        let text = line(65535, u32::MAX, &xp);
        assert_eq!(text.len(), Explore::SPEC.max_len());
        assert_eq!(text.len(), 153);
        assert!(text.len() <= MAX_LINE);
        roundtrip(&text);
        let xp = Explore {
            th: 8,
            fam: Fam::ProdVeh,
            k: 2,
            n: 3,
            ex: true,
            lp: -1204,
            ctx: 7,
            p: Probs::new(&[60_000, 30_000, 10_000]).unwrap(),
        };
        assert_eq!(
            line(31, 2705, &xp),
            "SC1 xp q=31 t=2705 th=8 fam=prod_veh k=2 n=3 ex=1 lp=-1204 ctx=7 p=60000,30000,10000"
        );
        assert!(Probs::new(&[PROB_ONE + 1]).is_none());
        assert!(Probs::new(&[-1]).is_none());
        assert!(Probs::new(&[]).is_none());
        let p = parse("SC1 xp q=1 t=2 th=8 fam=main k=1 n=1 ex=0 lp=0 ctx=7 p=100000").unwrap();
        assert_eq!(p.get("p"), Some(Val::List(List::new(&[PROB_ONE]).unwrap())));
        for bad in ["p=100001", "p=-1", "p=1,2,3,4,5,6,7,8,9", "p=-"] {
            let text = ["SC1 xp q=1 t=2 th=8 fam=main k=1 n=1 ex=0 lp=0 ctx=7 ", bad].concat();
            let want = if bad == "p=-" { LineError::Absent(7) } else { LineError::Value(7) };
            assert_eq!(parse(&text).map(|_| ()), Err(want), "{text}");
        }
        // A list of values outside 0..=PROB_ONE does not format as `p`.
        let mut vals = xp.vals();
        vals.v[7] = Val::List(List::new(&[200_000]).unwrap());
        assert_eq!(
            format_vals(&Explore::SPEC, 0, 0, vals.as_slice()).map(|_| ()),
            Err(LineError::Value(7))
        );
    }

    /// M2 S0 context groups: xa..xd are the 32 context names in order
    /// (the bot's feat_logic.rs `CTX_FEATURES`), xe the econ outputs.
    #[test]
    fn context_groups() {
        let names: Vec<&str> = [FeatGroup::Xa, FeatGroup::Xb, FeatGroup::Xc, FeatGroup::Xd]
            .iter()
            .flat_map(|g| g.elements().iter().copied())
            .collect();
        assert_eq!(names.len(), 32);
        assert_eq!(&names[..4], &["frame", "cash", "inc", "army"]);
        assert_eq!(&names[28..], &["ctry", "nen", "prof", "doct"]);
        assert_eq!(FeatGroup::Xe.elements().len(), 6);
        assert_eq!(FeatGroup::Xa.word(), "xa");
        assert_eq!(FeatGroup::Xe as usize, FEAT_ELEMENTS.len() - 1);
    }

    #[test]
    fn feature_groups_cover_their_vocabulary() {
        assert_eq!(FEAT_ELEMENTS.len(), FeatGroup::VOCAB.words.len());
        for e in FEAT_ELEMENTS {
            assert!((1..=LIST_MAX).contains(&e.len()));
        }
        assert_eq!(
            FeatGroup::Ot.elements(),
            &["veto", "vete", "mulo", "mule", "stale"]
        );
        // ho/he: hit points of the five capability classes of fo/fe.
        assert_eq!(FeatGroup::Ho.elements(), &FeatGroup::Fo.elements()[..5]);
        assert_eq!(FeatGroup::He.elements(), FeatGroup::Ho.elements());
    }

    fn collect(writer: &mut Writer, frame: u32, out: &mut Vec<String>) -> Emit {
        writer.emit(frame, &eng_close(), &mut |s| out.push(s.to_owned()))
    }

    #[test]
    fn writer_numbers_lines_and_skips_masked_classes() {
        let mut w = Writer::new(class::CORE, 8);
        let mut out = Vec::new();
        assert_eq!(collect(&mut w, 5, &mut out), Emit::Sent);
        let think = Think {
            th: 1,
            cand: 9,
            pre: 4,
            pick: 1,
            keep: 0,
            cost: 21000,
        };
        assert_eq!(
            w.emit(5, &think, &mut |s| out.push(s.to_owned())),
            Emit::Off
        );
        assert_eq!(collect(&mut w, 6, &mut out), Emit::Sent);
        assert_eq!(out.len(), 2);
        assert!(out[0].starts_with("SC1 ec q=0 t=5 "));
        assert!(out[1].starts_with("SC1 ec q=1 t=6 "));
        assert_eq!(w.seq(), 2);
    }

    #[test]
    fn writer_drops_past_the_cap_and_reports_a_gap() {
        let mut w = Writer::new(class::ALL, 3);
        let mut out = Vec::new();
        for _ in 0..5 {
            collect(&mut w, 100, &mut out);
        }
        // 3 sent, 2 dropped in frame 100; 1 more dropped in frame 101 after 3 more.
        assert_eq!(out.len(), 3);
        assert_eq!(w.pending_lost(), 2);
        assert_eq!(collect(&mut w, 101, &mut out), Emit::Sent);
        assert_eq!(out[3], "SC1 gap q=3 t=101 lost=2 from=100 to=100");
        assert!(out[4].starts_with("SC1 ec q=4 t=101 "));
        assert_eq!(collect(&mut w, 101, &mut out), Emit::Sent);
        assert_eq!(collect(&mut w, 101, &mut out), Emit::Dropped);
        assert_eq!(w.pending_lost(), 1);
        // flush reports it in the next frame even with nothing else to log.
        w.flush(102, &mut |s| out.push(s.to_owned()));
        assert_eq!(
            out.last().unwrap(),
            "SC1 gap q=6 t=102 lost=1 from=101 to=101"
        );
        assert_eq!(w.pending_lost(), 0);
        // Sequence numbers stayed consecutive: no number for a dropped line.
        for (i, l) in out.iter().enumerate() {
            assert_eq!(parse(l).unwrap().q as usize, i);
        }
    }

    #[test]
    fn writer_turns_a_bad_record_into_an_err_line() {
        let mut w = Writer::new(class::ALL, 8);
        let mut out = Vec::new();
        let pred = Prediction {
            op: 1,
            th: None,
            src: PredSrc::Rule,
            pc: Permille(2000),
            lo: Permille(0),
            ko: Permille(0),
            dur: 0,
            blo: Permille(0),
            bko: Permille(0),
        };
        assert_eq!(
            w.emit(7, &pred, &mut |s| out.push(s.to_owned())),
            Emit::Sent
        );
        assert_eq!(out, ["SC1 err q=0 t=7 code=format at=log a=6 b=3"]);
    }

    #[test]
    fn writer_sequence_wraps_at_65536() {
        let mut w = Writer::new(class::ALL, DEFAULT_LINES_PER_FRAME);
        let mut last = String::new();
        for i in 0..65537u32 {
            assert_eq!(
                w.emit(i / 16, &eng_close(), &mut |s| last = s.to_owned()),
                Emit::Sent
            );
        }
        assert!(last.starts_with("SC1 ec q=0 t=4096 "), "{last}");
    }

    #[test]
    fn writer_cap_has_room_for_a_gap() {
        assert_eq!(Writer::new(class::ALL, 0).cap(), 2);
        assert_eq!(Writer::new(class::ALL, DEFAULT_LINES_PER_FRAME).cap(), 31);
        assert_eq!(Writer::new(class::ALL, 1000).cap(), ENGINE_LOG_KEPT);
        const { assert!(DEFAULT_LINES_PER_FRAME * 8 < ENGINE_LOG_KEPT) };
    }

    #[test]
    fn contact_window_merges_short_breaks() {
        let mut w = ContactWindow::new();
        assert_eq!(w.sample(100, false, 15, 90), Step::Quiet);
        assert_eq!(w.sample(115, true, 15, 90), Step::Opened);
        assert_eq!(w.opened(), Some(115));
        assert_eq!(w.sample(130, true, 15, 90), Step::Continued);
        // Up to 90 frames without contact keep the window (the gap must be passed).
        assert_eq!(w.sample(205, false, 15, 90), Step::Quiet);
        assert_eq!(w.sample(220, true, 15, 90), Step::Continued);
        assert_eq!(w.sample(235, false, 15, 90), Step::Quiet);
        assert_eq!(
            w.sample(311, false, 15, 90),
            Step::Closed(Closed {
                opened: 115,
                last: 220,
                dur: 105,
                ctc: 45
            })
        );
        assert!(!w.is_open());
        // A new contact after the gap is a new engagement.
        assert_eq!(w.sample(400, true, 15, 90), Step::Opened);
        assert_eq!(
            w.close(),
            Some(Closed {
                opened: 400,
                last: 400,
                dur: 0,
                ctc: 15
            })
        );
        assert_eq!(w.close(), None);
    }

    #[test]
    fn contact_after_a_longer_break_is_a_new_window() {
        // Sparse samples: no sample without contact in between, but the
        // break (104 frames) is longer than the gap.
        let mut w = ContactWindow::new();
        assert_eq!(w.sample(100, true, 15, 90), Step::Opened);
        assert_eq!(w.sample(115, true, 15, 90), Step::Continued);
        assert_eq!(
            w.sample(219, true, 104, 90),
            Step::Reopened(Closed {
                opened: 100,
                last: 115,
                dur: 15,
                ctc: 30
            })
        );
        assert_eq!(w.opened(), Some(219));
        // Exactly the gap still continues.
        assert_eq!(w.sample(309, true, 90, 90), Step::Continued);
        assert_eq!(
            w.close(),
            Some(Closed {
                opened: 219,
                last: 309,
                dur: 90,
                ctc: 194
            })
        );
    }

    #[test]
    fn who_ignores_order_and_tells_sets_apart() {
        let a = Who::new()
            .with(1 << 47 | 5)
            .with(1 << 47 | 9)
            .with(1 << 47 | 2);
        let b = Who::new()
            .with(1 << 47 | 2)
            .with(1 << 47 | 5)
            .with(1 << 47 | 9);
        let c = Who::new().with(1 << 47 | 2).with(1 << 47 | 5);
        assert_eq!(a.value(), b.value());
        assert_ne!(a.value(), c.value());
        assert_eq!(Who::new().value(), Hex32(0));
    }

    #[test]
    fn log_cost_is_the_host_formula() {
        assert_eq!(log_host_ops(0), 50);
        assert_eq!(log_host_ops(MAX_LINE), 210);
    }

    /// `docs/log-format.schema.tsv` equals [`write_schema`];
    /// `BOTLOG_BLESS=1` rewrites it.
    #[test]
    fn schema_file_is_current() {
        let mut text = String::new();
        write_schema(&mut |s| text.push_str(s));
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/log-format.schema.tsv"
        );
        if std::env::var_os("BOTLOG_BLESS").is_some() {
            std::fs::write(path, &text).unwrap();
        }
        let file = std::fs::read_to_string(path).unwrap_or_default();
        assert!(
            file == text,
            "docs/log-format.schema.tsv is stale: BOTLOG_BLESS=1 cargo test -p statecraft-core botlog"
        );
    }
}
