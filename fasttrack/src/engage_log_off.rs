//! ft/main F2: `engage_log` of the play build (feature `play`). The same
//! hooks as `engage_log.rs`, doing nothing: the play build's module log
//! carries the banter only, and spends no operations on SC1 lines. Keep the
//! signatures in step with `engage_log.rs` (the play build fails to compile
//! otherwise).
use crate::operations::Ops;
use crate::perception::WorldView;
use crate::strategy::Strategy;
use crate::features::{FightEval, ThinkCands};
use crate::tactics::{Rule, Squad};

pub fn hello(_s: usize, _house: i64, _domains: i64, _frame: i32) {}

pub fn begin_frame(_seats: usize, _frame: i32) {}

pub fn sensing(_s: usize) {}

pub fn lost(_seat: usize, _op: u8, _handle: i64, _value: i32) {}

pub fn killed(_op: usize, _value: i64) {}

pub fn refused(_s: usize, _command: i64, _reason: i64, _frame: i32) {}

pub fn end_frame(_seats: usize, _frame: i32) {}

pub fn after_tactics(_s: usize, _ops: &Ops, _world: &WorldView, _strat: &Strategy, _frame: i32) {}

/// M2 S0: no `xp` line in the play build.
#[allow(dead_code)] // called only from log-build code so far
pub(crate) fn xp(_s: usize, _frame: i32, _due: i32, _th: u16, _fam: crate::botlog::Fam, _pick: &crate::xp_logic::Pick) {}

pub fn think_id(_s: usize) -> u16 {
    0
}

pub fn think(_s: usize, _th: u16, _strat: &Strategy, _world: &WorldView, _ops: &Ops, _t: &ThinkCands, _frame: i32) {}

#[allow(clippy::too_many_arguments)]
pub fn fight(_sq: &Squad, _rule: &Rule, _units: i64, _defenses: i64, _eval: &FightEval, _adj: Option<i64>, _score: i64, retreat: bool, _frame: i32) -> bool {
    retreat
}

#[allow(clippy::too_many_arguments)]
pub fn aa_icpt(_s: usize, _frame: i32, _point: i64, _go: bool, _rej: Option<crate::botlog::Reject>, _n: i64, _val: i64, _our_eta: i64, _en_eta: i64, _danger: i64, _air_value: i64, _fire_margin: i64) {}

/// Same fields as the log build's (read only there).
#[allow(dead_code)]
#[derive(Clone, Copy)]
pub struct AaCand {
    pub go: bool,
    pub sel: bool,
    pub net: i64,
    pub n: i64,
    pub val: i64,
    pub bud: i64,
    pub pri: i64,
    pub def: i64,
    pub en: i64,
}

pub fn aa_choice(_s: usize, _frame: i32, _op: u8, _tgt: i64, _dur: i64, _cands: &[AaCand]) {}

/// Same fields as the log build's (read only there).
#[allow(dead_code)]
#[derive(Clone, Copy)]
pub struct DCand {
    pub act: crate::botlog::Act,
    pub tgt: i64,
    pub net: i64,
    pub adj: Option<i64>,
    pub ps: i64,
    pub lo: i64,
    pub dur: i64,
    pub ok: bool,
    pub n: i64,
    pub val: i64,
    pub bud: i64,
    pub pri: i64,
    pub eta: Option<i64>,
    pub def: i64,
    pub en: i64,
}

impl DCand {
    #[allow(dead_code)]
    pub const NONE: DCand = DCand { act: crate::botlog::Act::Other, tgt: 0, net: 0, adj: None, ps: 0, lo: 0, dur: 0, ok: true, n: 0, val: 0, bud: 0, pri: 0, eta: None, def: 0, en: 0 };
}

#[allow(dead_code)]
pub fn rule_pick(n: usize, k: usize) -> crate::xp_logic::Pick {
    crate::xp_logic::Pick { k, ex: false, lp: 0, n: n as u16, p: [0; crate::xp_logic::LIST], np: 0 }
}

#[allow(clippy::too_many_arguments)]
pub fn go_hold(_s: usize, _frame: i32, _fam: crate::botlog::Fam, _tgt: i64, _go: bool, _net: i64, _n: i64, _val: i64, _en: i64) {}

#[allow(dead_code)]
pub fn decision(_s: usize, _frame: i32, _fam: crate::botlog::Fam, _c: &[DCand], _chosen: usize, _pick: Option<&crate::xp_logic::Pick>) -> u16 {
    0
}

/// Same fields as the log build's (read only there).
#[allow(dead_code)]
#[derive(Clone, Copy)]
pub struct Choice {
    pub fam: crate::botlog::Fam,
    pub act: crate::botlog::Act,
    pub sel: bool,
    pub rej: crate::botlog::Reject,
    pub net: i64,
    pub n: i64,
    pub val: i64,
    pub bud: i64,
    pub pri: i64,
    pub eta: i64,
    pub def: i64,
    pub en: i64,
}

impl Choice {
    pub const fn new(fam: crate::botlog::Fam, act: crate::botlog::Act) -> Self {
        Self { fam, act, sel: false, rej: crate::botlog::Reject::Other, net: 0, n: 0, val: 0, bud: 0, pri: 0, eta: -1, def: 0, en: 0 }
    }
}

pub fn choice(_s: usize, _frame: i32, _tgt: i64, _dur: i64, _cands: &[Choice]) {}
