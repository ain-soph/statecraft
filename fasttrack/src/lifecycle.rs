//! Shared births and log-only production lifetimes. Sample a bounded slice each frame for
//! departures without a Killed event. A missing handle alone proves no kill.
use super::*;

pub const BIRTH: i32 = 101;

#[cfg(feature = "play")]
pub fn install() {
    let Ok(birth) = Trigger::on(Event::BIRTH).enqueue(BIRTH).done() else { return };
    let Ok(transfer) = Trigger::on(Event::HOUSE_TRANSFERRED).enqueue(TRANSFER).done() else { return };
    let mut find = Find::types(TypeRef::any(NameKind::TechnoType));
    let mut page = [0; 64];
    let mut after = 0;
    while let Ok((n, next)) = find.page(&mut page, after) {
        for &ty in &page[..n] {
            let _ = birth.bind(TypeRef(ty));
            let _ = transfer.bind(TypeRef(ty));
        }
        if next == 0 { break; }
        after = next;
    }
}

#[cfg(not(feature = "play"))]
pub const KILLED: i32 = 104;
#[cfg(not(feature = "play"))]
pub const BOARD: i32 = 102;
pub const TRANSFER: i32 = 103;
#[cfg(not(feature = "play"))]
const CAP: usize = 512;
#[cfg(not(feature = "play"))]
#[derive(Clone, Copy, Default)]
struct Unit {
    h: i64,
    owner: i64,
    seen: bool,
    exit: Option<(i32, &'static str)>,
}
#[cfg(not(feature = "play"))]
struct Ledger {
    units: [Unit; CAP],
    used: usize,
    next: usize,
    join: loss_join::Join<{ perception::MAX_OWN * MAX_SEATS }>,
    now: i32,
}

#[cfg(not(feature = "play"))]
fn ledger() -> &'static mut Ledger {
    static mut BOOK: Ledger = Ledger {
        units: [Unit {
            h: 0,
            owner: 0,
            seen: false,
            exit: None,
        }; CAP],
        used: 0,
        next: 0,
        join: loss_join::Join::NEW,
        now: 0,
    };
    // SAFETY: single-threaded callbacks, no nested ledger accesses.
    unsafe { &mut *(&raw mut BOOK) }
}

#[cfg(not(feature = "play"))]
pub fn install() {
    // Separate from the gameplay Killed trigger, whose lazy subscriptions
    // and statistics must stay identical in play and log builds.
    let (Ok(kill), Ok(birth), Ok(board), Ok(transfer)) = (
        Trigger::on(Event::KILLED).enqueue(KILLED).done(),
        Trigger::on(Event::BIRTH).enqueue(BIRTH).done(),
        Trigger::on(Event::TRANSPORT_ENTERED).enqueue(BOARD).done(),
        Trigger::on(Event::HOUSE_TRANSFERRED)
            .enqueue(TRANSFER)
            .done(),
    ) else {
        vera20k_sdk::log("SC life_error install");
        return;
    };
    let mut find = Find::types(TypeRef::any(NameKind::TechnoType));
    let mut page = [0; 64];
    let mut after = 0;
    loop {
        let Ok((n, next)) = find.page(&mut page, after) else {
            vera20k_sdk::log("SC life_error types");
            break;
        };
        if !loss_join::bind_page(&page[..n], [kill, birth, board, transfer], |tr, ty| {
            tr.bind(TypeRef(ty)).is_ok()
        }) {
            vera20k_sdk::log("SC life_error bind");
            return;
        }
        if next == 0 {
            break;
        }
        after = next;
    }
}

pub fn birth(r: &EventRecord) {
    if r.subject == 0 {
        return;
    }
    #[cfg(not(feature = "play"))]
    prof!("earmark.event.begin");
    let obj = Techno(r.subject);
    let owner = get(obj, Prop::Owner).unwrap_or(0);
    let g = seats();
    for seat in &mut g.list[..g.len] {
        if owner == 0 || seat.house == owner {
            seat.prod.ledger.birth(r.subject, r.other, r.frame, owner);
        }
    }
    #[cfg(not(feature = "play"))]
    prof!("earmark.event.end");
    #[cfg(not(feature = "play"))]
    if owner != 0 && g.list[..g.len].iter().any(|s| s.house == owner) {
        log_birth(r, obj, owner);
    }
}

#[cfg(not(feature = "play"))]
fn log_birth(r: &EventRecord, obj: Techno, owner: i64) {
    let Ok(ty) = get(obj, Prop::Type) else { return };
    let book = ledger();
    if book.units[..book.used].iter().any(|u| u.h == r.subject) {
        return;
    }
    let i = book.units[..book.used]
        .iter()
        .position(|u| u.h == 0)
        .unwrap_or(book.used);
    let Some(u) = book.units.get_mut(i) else {
        vera20k_sdk::log("SC life_error capacity");
        return;
    };
    book.used = book.used.max(i + 1);
    *u = Unit {
        h: r.subject,
        owner,
        exit: None,
        seen: get(obj, Prop::OnMap) == Ok(1),
    };
    Line::new()
        .text("SC life birth")
        .kv("f", r.frame.into())
        .kv("h", u.h)
        .kv("owner", owner)
        .kv("ty", ty)
        .kv("factory", r.other)
        .log();
}

#[cfg(not(feature = "play"))]
fn close(u: &mut Unit, frame: i32, reason: &str) {
    Line::new()
        .text("SC life ")
        .text(reason)
        .kv("f", frame.into())
        .kv("h", u.h)
        .log();
    *u = Unit::default();
}

pub fn transfer(r: &EventRecord) {
    if r.subject == 0 { return; }
    let g = seats();
    for (s, seat) in g.list[..g.len].iter_mut().enumerate() {
        seat.prod.ledger.forget_birth(r.subject);
        if seat.house == r.house {
            #[cfg(not(feature = "play"))]
            crate::earmark_log::context(s, r.frame, seat.ops.now, seat.ops.ops[operations::OP_ATTACK as usize].squad.mode);
            seat.ops.transferred(s, r.subject);
            seat.prod.ledger.factory_lost(r.subject);
        }
    }
    #[cfg(not(feature = "play"))]
    depart(r);
}

#[cfg(not(feature = "play"))]
pub fn depart(r: &EventRecord) {
    if r.subject == 0 {
        return;
    }
    let b = ledger();
    if let Some(u) = b.units[..b.used].iter_mut().find(|u| u.h == r.subject) {
        close(
            u,
            r.frame,
            if r.key == BOARD { "board" } else { "transfer" },
        );
    }
}

#[cfg(not(feature = "play"))]
pub fn killed(r: &EventRecord) {
    if r.subject == 0 {
        return;
    }
    let b = ledger();
    let matched = b.join.killed(r.subject, r.frame);
    if let Some(u) = b.units[..b.used].iter_mut().find(|u| u.h == r.subject) {
        close(u, r.frame, "killed");
    }
    if let Some(loss) = matched {
        engage_log::confirmed_loss(loss);
    }
}

#[cfg(not(feature = "play"))]
pub fn removed(loss: loss_join::Loss) {
    let b = ledger();
    match b.join.removed(loss, b.now) {
        Ok(Some(loss)) => engage_log::confirmed_loss(loss),
        Ok(None) => {}
        Err(()) => vera20k_sdk::log("SC life_error pending"),
    }
}

#[cfg(not(feature = "play"))]
const STRIDE: usize = 8;

#[cfg(not(feature = "play"))]
pub fn step(frame: i32) {
    let b = ledger();
    b.now = frame;
    b.join.expire(frame);
    // Events normally precede Frame, but a batch can spill into the next
    // frame. Delay sampled exits too, retaining the original observation time.
    for _ in 0..STRIDE {
        let old = (b.next + CAP - STRIDE * loss_join::GRACE as usize) % CAP;
        let prior = &mut b.units[old];
        if let Some((at, reason)) = prior.exit {
            close(prior, at, reason);
        }
        let u = &mut b.units[b.next];
        b.next = (b.next + 1) % CAP;
        if u.h == 0 {
            continue;
        }
        let obj = Techno(u.h);
        let owner = get(obj, Prop::Owner).ok();
        let on_map = get(obj, Prop::OnMap).ok();
        if let Some(reason) = elog_logic::departure(u.owner, u.seen, owner, on_map) {
            u.exit = Some((frame, reason));
        } else {
            u.seen |= on_map == Some(1);
        }
    }
}
