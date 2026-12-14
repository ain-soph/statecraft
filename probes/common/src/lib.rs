//! Helpers shared by the P0 probes (P0-TASKS W2, W3). Not a bot itself.
//!
//! - [`Line`]: one log line in a fixed buffer, no allocator, no `core::fmt`.
//! - [`Slot`]: module-global state without `static mut` (as
//!   `crates/wasm/src/slot.rs`).
//! - `sim` (wasm32 only): the seat read and status names.
#![cfg_attr(not(test), no_std)]

use core::cell::{Cell, UnsafeCell};

/// Longest line a probe writes. The engine keeps 256 log lines and cuts
/// none of them (only the in-game message list shows a shortened copy).
pub const LINE_CAP: usize = 512;

/// One log line built in place. Text past [`LINE_CAP`] is dropped at a
/// character boundary, so [`Line::as_str`] is always valid UTF-8.
pub struct Line {
    buf: [u8; LINE_CAP],
    len: usize,
}

impl Default for Line {
    fn default() -> Self {
        Self::new()
    }
}

impl Line {
    pub const fn new() -> Self {
        Self {
            buf: [0; LINE_CAP],
            len: 0,
        }
    }

    /// Appends `text`, cut at the last whole character that fits.
    pub fn s(&mut self, text: &str) -> &mut Self {
        let room = LINE_CAP - self.len;
        let mut take = text.len().min(room);
        while !text.is_char_boundary(take) {
            take -= 1;
        }
        self.buf[self.len..self.len + take].copy_from_slice(&text.as_bytes()[..take]);
        self.len += take;
        self
    }

    /// Appends `text` as one field value: spaces, `=` and control
    /// characters become `_`, an empty text is `""`.
    pub fn word(&mut self, text: &str) -> &mut Self {
        if text.is_empty() {
            return self.s("\"\"");
        }
        for c in text.chars() {
            let mut one = [0u8; 4];
            let safe = if c.is_control() || c == ' ' || c == '=' { '_' } else { c };
            if self.len + safe.len_utf8() > LINE_CAP {
                break;
            }
            self.s(safe.encode_utf8(&mut one));
        }
        self
    }

    /// Appends `value` in decimal.
    pub fn i(&mut self, value: i64) -> &mut Self {
        let mut digits = [0u8; 20];
        let mut n = value.unsigned_abs();
        let mut at = digits.len();
        loop {
            at -= 1;
            digits[at] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        if value < 0 {
            self.s("-");
        }
        // Only ASCII digits were written.
        self.s(core::str::from_utf8(&digits[at..]).unwrap_or("?"))
    }

    /// Appends `value` as `0x` and lowercase hexadecimal.
    pub fn hex(&mut self, value: u64) -> &mut Self {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut digits = [0u8; 16];
        let mut n = value;
        let mut at = digits.len();
        loop {
            at -= 1;
            digits[at] = HEX[(n & 15) as usize];
            n >>= 4;
            if n == 0 {
                break;
            }
        }
        self.s("0x");
        self.s(core::str::from_utf8(&digits[at..]).unwrap_or("?"))
    }

    /// Appends ` key=value` with a decimal value.
    pub fn kv(&mut self, key: &str, value: i64) -> &mut Self {
        self.s(" ").s(key).s("=").i(value)
    }

    /// Appends ` key=value` with a text value (see [`Line::word`]).
    pub fn kw(&mut self, key: &str, value: &str) -> &mut Self {
        self.s(" ").s(key).s("=").word(value)
    }

    pub fn as_str(&self) -> &str {
        // Only whole characters are ever copied in.
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// One module-global value, borrowed through [`Slot::with`] (copied from
/// `crates/wasm/src/slot.rs`, which that crate does not export).
pub struct Slot<T> {
    busy: Cell<bool>,
    value: UnsafeCell<T>,
}

// SAFETY: a module instance runs on one thread, and the engine never
// reenters a module (RFC 0001 section 5); `with` traps on a nested borrow.
unsafe impl<T> Sync for Slot<T> {}

impl<T> Slot<T> {
    pub const fn new(value: T) -> Self {
        Self {
            busy: Cell::new(false),
            value: UnsafeCell::new(value),
        }
    }

    /// Runs `f` on the value. A nested call panics (stops the bot) instead
    /// of aliasing the borrow.
    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        if self.busy.replace(true) {
            panic!("Slot::with reentered");
        }
        // SAFETY: `busy` guarantees this is the only live borrow.
        let result = f(unsafe { &mut *self.value.get() });
        self.busy.set(false);
        result
    }
}

/// Engine calls shared by the probes.
#[cfg(target_arch = "wasm32")]
pub mod sim {
    use vera20k_sdk::prelude::*;
    use vera20k_sdk::{Result, get, set};

    use crate::Line;

    /// The short name of a failed call's status.
    pub fn status_name(status: Status) -> &'static str {
        match status {
            Status::Gone => "Gone",
            Status::NotFound => "NotFound",
            Status::Refused => "Refused",
            Status::Unsupported => "Unsupported",
        }
    }

    /// `ok` or the failed status's name.
    pub fn outcome<T>(result: &Result<T>) -> &'static str {
        match result {
            Ok(_) => "ok",
            Err(status) => status_name(*status),
        }
    }

    /// The house this bot plays: the global `SeatHouse` (0 or a failed
    /// read: none). One instance plays one seat (DESIGN 2.3).
    pub fn seat() -> Result<House> {
        let prop = Prop::named("SeatHouse")?;
        match get(Global, prop)? {
            0 => Err(Status::NotFound),
            house => Ok(House(house)),
        }
    }

    /// Writes the house's `ControlDomains` and reads it back:
    /// `(write outcome, value read back or -1)`.
    pub fn claim(house: House, mask: i64) -> (Result<()>, i64) {
        let wrote = set(house, Prop::ControlDomains, mask);
        let now = get(house, Prop::ControlDomains).unwrap_or(-1);
        (wrote, now)
    }

    /// The house's array index (`Index`), -1 when unreadable.
    pub fn house_index(house: House) -> i64 {
        get(house, Prop::Index).unwrap_or(-1)
    }

    pub fn emit(line: &Line) {
        log(line.as_str());
    }

    /// The noop probes (T3): claim `mask`, give no orders, log the house's
    /// state every [`noop::EVERY`] frames.
    pub mod noop {
        use core::sync::atomic::{AtomicI64, Ordering};

        use vera20k_sdk::prelude::*;
        use vera20k_sdk::get;

        use super::{claim, emit, house_index, outcome, seat, status_name};
        use crate::Line;

        pub const EVERY: i32 = 900;

        static HOUSE: AtomicI64 = AtomicI64::new(0);

        /// `on_scenario_start`: the claim, one line.
        pub fn start(name: &str, mask: i64) {
            let mut line = Line::new();
            line.s(name).s(" start");
            match seat() {
                Ok(house) => {
                    HOUSE.store(house.0, Ordering::Relaxed);
                    let (wrote, now) = claim(house, mask);
                    line.kv("index", house_index(house)).kv("mask", mask);
                    line.kw("set", outcome(&wrote)).kv("domains", now);
                }
                Err(status) => {
                    line.kw("seat", status_name(status));
                }
            }
            emit(&line);
        }

        /// `on_frame`: one state line on frames divisible by [`EVERY`].
        pub fn frame(name: &str) {
            let now = vera20k_sdk::frame();
            if now % EVERY != 0 {
                return;
            }
            let house = House(HOUSE.load(Ordering::Relaxed));
            if house.is_none() {
                return;
            }
            let mut line = Line::new();
            line.s(name).s(" state").kv("frame", now as i64);
            line.kv("domains", get(house, Prop::ControlDomains).unwrap_or(-1));
            line.kv("money", house.money().unwrap_or(-1));
            line.kv("defeated", get(house, Prop::IsDefeated).unwrap_or(-1));
            emit(&line);
        }
    }

    /// The late-claim noop probes (T3b, ACCEPT S1b.1b): `ControlDomains=0`
    /// at the start, so the native AI plays the whole house and builds a
    /// base; `mask` is claimed on the first frame at or after
    /// [`noop_late::CLAIM_AT`]; no orders ever. A state line every
    /// [`noop::EVERY`] frames throughout, as the noop probes.
    pub mod noop_late {
        use core::sync::atomic::{AtomicBool, AtomicI64, Ordering};

        use vera20k_sdk::prelude::*;
        use vera20k_sdk::get;

        use super::noop::EVERY;
        use super::{claim, emit, house_index, outcome, seat, status_name};
        use crate::Line;

        /// The claim frame (`T3B_CLAIM_AT` in gen_p0b.py).
        pub const CLAIM_AT: i32 = 3000;

        static HOUSE: AtomicI64 = AtomicI64::new(0);
        static CLAIMED: AtomicBool = AtomicBool::new(false);

        /// `on_scenario_start`: writes `ControlDomains=0` (claims nothing),
        /// one line.
        pub fn start(name: &str) {
            let mut line = Line::new();
            line.s(name).s(" start");
            match seat() {
                Ok(house) => {
                    HOUSE.store(house.0, Ordering::Relaxed);
                    let (wrote, now) = claim(house, 0);
                    line.kv("index", house_index(house)).kv("mask", 0);
                    line.kw("set", outcome(&wrote)).kv("domains", now);
                }
                Err(status) => {
                    line.kw("seat", status_name(status));
                }
            }
            emit(&line);
        }

        /// `on_frame`: the one claim line at [`CLAIM_AT`], then the state
        /// line on frames divisible by [`EVERY`].
        pub fn frame(name: &str, mask: i64) {
            let now = vera20k_sdk::frame();
            let house = House(HOUSE.load(Ordering::Relaxed));
            if now >= CLAIM_AT && !CLAIMED.swap(true, Ordering::Relaxed) {
                let mut line = Line::new();
                line.s(name).s(" claim").kv("frame", now as i64);
                if house.is_none() {
                    line.kw("seat", "none");
                } else {
                    let (wrote, after) = claim(house, mask);
                    line.kw("set", outcome(&wrote)).kv("domains", after);
                }
                emit(&line);
            }
            if now % EVERY != 0 || house.is_none() {
                return;
            }
            let mut line = Line::new();
            line.s(name).s(" state").kv("frame", now as i64);
            line.kv("domains", get(house, Prop::ControlDomains).unwrap_or(-1));
            line.kv("money", house.money().unwrap_or(-1));
            line.kv("defeated", get(house, Prop::IsDefeated).unwrap_or(-1));
            emit(&line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_words() {
        let mut line = Line::new();
        line.s("T").kv("a", 0).kv("b", -12).kv("c", i64::MIN).s(" h=").hex(0xf);
        line.kw("v", "two words=x").kw("e", "");
        assert_eq!(
            line.as_str(),
            "T a=0 b=-12 c=-9223372036854775808 h=0xf v=two_words_x e=\"\""
        );
    }

    #[test]
    fn hex_of_zero_and_max() {
        let mut line = Line::new();
        line.hex(0).s(" ").hex(u64::MAX);
        assert_eq!(line.as_str(), "0x0 0xffffffffffffffff");
    }

    #[test]
    fn overflow_cuts_at_a_character_boundary() {
        let mut line = Line::new();
        line.s(&"x".repeat(LINE_CAP - 1));
        line.s("é");
        assert_eq!(line.len(), LINE_CAP - 1);
        line.s("y").s("z");
        assert_eq!(line.len(), LINE_CAP);
        assert!(line.as_str().ends_with('y'));
    }

    #[test]
    fn slot_borrows() {
        static S: Slot<u32> = Slot::new(1);
        S.with(|v| *v += 1);
        assert_eq!(S.with(|v| *v), 2);
    }
}
