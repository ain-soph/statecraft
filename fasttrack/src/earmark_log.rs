//! Non-play ownership events. A monotonically increasing record number
//! detects gaps in the captured stream, independently of production seq.
use crate::{
    operations::Entry,
    production::ledger::{Birth, Mark},
    util::Line,
};

static mut CONTEXT: (usize, i32, i32, u8) = (0, 0, 0, 0);
static mut RECORD: u32 = 0;

pub fn context(seat: usize, frame: i32, epoch: i32, mode: u8) {
    // SAFETY: the single-threaded WASM host runs one seat callback at a time.
    unsafe {
        CONTEXT = (seat, frame, epoch, mode);
    }
}

fn start(event: &str, seq: u32, ask: u32, plan: u32, role: u8, owner: u8) -> Line {
    // SAFETY: no reference to either static escapes this call.
    let ((seat, frame, epoch, mode), n) = unsafe {
        RECORD = RECORD.wrapping_add(1);
        (CONTEXT, RECORD)
    };
    let mut l = Line::new();
    l.text("SC earmark ")
        .text(event)
        .kv("n", n.into())
        .kv("s", seat as i64)
        .kv("f", frame.into())
        .kv("ep", epoch.into())
        .kv("mode", mode.into())
        .kv("seq", seq.into())
        .kv("ask", ask.into())
        .kv("plan", plan.into())
        .kv("role", role.into())
        .kv("purpose", owner.into());
    l
}

pub fn order(event: &str, m: &Mark) {
    start(event, m.seq, m.ask_id, m.plan_id, m.role, m.owner)
        .kv("ty", m.ty)
        .kv("factory", m.factory)
        .kv("kind", m.kind.into())
        .log();
}

/// A negative retry count means the order has no active bidding row.
pub fn expired(m: &Mark, retry: i32) {
    start("expire", m.seq, m.ask_id, m.plan_id, m.role, m.owner)
        .kv("ty", m.ty)
        .kv("factory", m.factory)
        .kv("kind", m.kind.into())
        .kv("site", m.site)
        .kv("retry", retry.into())
        .log();
}

pub fn ask_end(a: &crate::production::Ask, frame: i32) {
    start("ask_end", 0, a.id, a.plan_id, a.role, a.op)
        .kv("ty", a.ty)
        .kv("site", a.site)
        .kv("at", frame.into())
        .kv("until", a.until.into())
        .kv("member_until", a.member_until.into())
        .kv("remaining", a.count.into())
        .log();
}

pub fn deny(m: &Mark, h: i64, reason: &str) {
    start("deny", m.seq, m.ask_id, m.plan_id, m.role, m.owner)
        .kv("h", h)
        .kv("ty", m.ty)
        .kv("site", m.site)
        .text(" reason=")
        .text(reason)
        .log();
}

pub fn birth(b: Birth, m: Option<Mark>) {
    let Some(m) = m else {
        if b.attempts >= 2 {
            start("ambiguous", 0, 0, 0, 0, 0)
                .kv("h", b.h)
                .kv("ty", b.ty)
                .kv("bf", b.frame.into())
                .kv("producer", b.producer)
                .log();
        }
        return;
    };
    let how = if b.clone && b.attempts == 0 {
        "inferred"
    } else if b.clone {
        "clone"
    } else if b.producer != 0 && b.producer == m.factory {
        "exact"
    } else if m.factory != 0 {
        "near"
    } else {
        "fifo"
    };
    start("birth", m.seq, m.ask_id, m.plan_id, m.role, m.owner)
        .kv("h", b.h)
        .kv("bf", b.frame.into())
        .kv("vf", b.visible.into())
        .text(" match=")
        .text(how)
        .kv("ty", b.ty)
        .kv("producer", b.producer)
        .kv("factory", m.factory)
        .log();
}

pub fn crew_enrollment(e: &Entry, from: u8, site: i64) {
    start("enroll", 0, e.ask_id, e.plan_id, e.role, e.purpose)
        .kv("h", e.handle)
        .kv("site", site)
        .kv("from", from.into())
        .kv("to", e.op.into())
        .kv("ty", e.ty)
        .log();
}

pub fn member(event: &str, e: &Entry, to: u8, reason: u8) {
    if e.plan_id == 0 {
        return;
    }
    start(event, e.seq, e.ask_id, e.plan_id, e.role, e.purpose)
        .kv("h", e.handle)
        .kv("from", if event == "attach" { 0 } else { e.op.into() })
        .kv("to", to.into())
        .kv("reason", reason.into())
        .kv("ty", e.ty)
        .log();
}

pub fn missing(event: &str, h: i64, ty: i64) {
    start(event, 0, 0, 0, 0, 0).kv("h", h).kv("ty", ty).log();
}
