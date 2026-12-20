//! Independent observation of completed roster writes and published state.
//! The row number detects log gaps separately from earmark authorizations.
use crate::{operations::Entry, util::Line};

static mut ROW: u32 = 0;

pub fn record(action: &str, e: &Entry) {
    // SAFETY: the host invokes callbacks serially for this seat.
    let n = unsafe {
        ROW = ROW.wrapping_add(1);
        ROW
    };
    // Fixed-width hex avoids repeated decimal division inside the scheduler.
    let mut bytes = *b"SC own __________ ................................................";
    bytes[7..7 + action.len()].copy_from_slice(action.as_bytes());
    let fields = [
        n,
        (e.handle >> 32) as u32,
        e.handle as u32,
        e.plan_id,
        e.epoch as u32,
        u32::from_be_bytes([e.op, e.role, e.purpose, e.loan_reason]),
    ];
    for (i, field) in fields.into_iter().enumerate() {
        for j in 0..8 {
            bytes[18 + 8 * i + j] = b"0123456789abcdef"[((field >> (28 - 4 * j)) & 15) as usize];
        }
    }
    if let Ok(line) = core::str::from_utf8(&bytes[..66]) {
        vera20k_sdk::log(line);
    }
}

pub fn snapshot(epoch: i32, roster: &[Entry], detached: &[Entry]) {
    Line::new()
        .text("SC roster")
        .kv("ep", epoch.into())
        .kv("active", roster.len() as i64)
        .kv("absent", detached.len() as i64)
        .log();
    for e in roster {
        record("active", e);
    }
    for e in detached {
        record("absent", e);
    }
}
