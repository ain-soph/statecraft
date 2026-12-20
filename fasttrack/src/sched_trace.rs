//! Diagnostic build only. A bot instance owns one seat. The raw stream is
//! grouped by launch seat and frame offline. Negative values are outcomes,
//! nonnegative values are inclusive budget_left deltas of returned calls.
//! No host calls while a reference into the buffer is live.
use vera20k_sdk::budget_left;

const CAP: usize = 48;
static mut ROWS: [(&str, i32); CAP] = [("", 0); CAP];
static mut COUNT: usize = 0;

pub fn record(name: &'static str, value: i32) {
    unsafe {
        if COUNT < CAP {
            ROWS[COUNT] = (name, value);
        }
        COUNT += 1;
    }
}

pub fn finish(frame: i32, phase: i32, own: usize, enemy: usize, tail: i32) {
    let n = unsafe {
        let n = COUNT;
        COUNT = 0;
        n
    };
    let left = budget_left();
    if n == 0 && left > 200_000 {
        return;
    }
    // Keep log formatting out of the measured segments. Leave room for
    // returning to the engine even if this was already a very heavy frame.
    if left < 10_000 {
        return;
    }
    let mut line = crate::Line::new();
    line.text("SC slice").kv("f", frame.into()).kv("p", phase.into())
        .kv("own", own as i64).kv("enemy", enemy as i64)
        .kv("left", left.into()).kv("tail", (tail - left).into()).kv("n", n as i64);
    for i in 0..n.min(CAP) {
        if i % 7 == 0 {
            line.log();
            if budget_left() < 10_000 {
                return;
            }
            line = crate::Line::new();
            line.text("SC part").kv("f", frame.into()).kv("i", i as i64);
        }
        let (name, value) = unsafe { ROWS[i] };
        line.kv(name, value.into());
    }
    line.log();
    if budget_left() > 5_000 {
        crate::Line::new().text("SC trace_cost").kv("f", frame.into())
            .kv("format", (left - budget_left()).into()).log();
    }
}
