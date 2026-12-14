//! `ini-probe.wasm` (P0-TASKS W2, DESIGN 8.5 T11, 7.4, R5): can a bot read
//! a custom rules section with `rules_get`? In `on_scenario_start` (the
//! rules layer's `rules_get` answers `Unsupported` in `vera_init`) it reads
//! one key per line and logs `ini-probe item=<name> ... result=<status>`:
//!
//! - `general`: a stock key (`[General] BuildSpeed`), so a failure of the
//!   custom items is not a failure of `rules_get` itself;
//! - `basic`: the map's own `[Basic] Name`, which reads only if map
//!   sections reach the merged rules;
//! - `profile`, `missing`, `nosection`, `level` (an illegal integer),
//!   `comment`, `empty`, `long` (a value longer than the buffer), `case`
//!   (the section and key in other letter case) from `[StateCraft]`;
//! - `seat`: `Profile` from `[StateCraft.House<Index>]`, `Index` being the
//!   seat house's array index read through `SeatHouse`, so two seats read
//!   two sections; the line names the section and the profile the bot
//!   would use (the seat section, else `[StateCraft]`, else the default).
//!
//! On frame 2 it reads `[StateCraft] Profile` once more (`item=frame2`).
//! The probe never claims or orders: the engine's default claim stays.
//! The save/load item waits for the scenario tool (P0-TASKS X8).
#![cfg_attr(target_arch = "wasm32", no_std)]

/// Profiles the probe accepts; anything else falls back to [`DEFAULT`].
pub const PROFILES: [&str; 3] = ["Balanced", "Aggressive", "Turtle"];
pub const DEFAULT: &str = "Balanced";

/// The accepted profile `text` names, ignoring case and surrounding blanks.
pub fn profile(text: &str) -> Option<&'static str> {
    let text = text.trim();
    PROFILES
        .iter()
        .copied()
        .find(|name| name.eq_ignore_ascii_case(text))
}

/// A decimal integer, surrounding blanks ignored.
pub fn integer(text: &str) -> Option<i64> {
    let text = text.trim();
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut value: i64 = 0;
    for b in digits.bytes() {
        value = value.checked_mul(10)?.checked_add(i64::from(b - b'0'))?;
    }
    Some(if negative { -value } else { value })
}

#[cfg(target_arch = "wasm32")]
mod bot {
    use probe_common::Line;
    use probe_common::sim::{emit, house_index, seat, status_name};
    use vera20k_sdk::prelude::*;

    use super::{DEFAULT, integer, profile};

    /// Large enough for every item except `long`.
    const BUF: usize = 64;

    /// Reads `[section] key` into a fresh line: `item=` and the result,
    /// then `value=` when the read succeeded. Returns the line for more
    /// fields and whether it read.
    fn read<'b>(
        item: &str,
        section: &str,
        key: &str,
        buf: &'b mut [u8],
    ) -> (Line, Option<&'b str>) {
        let mut line = Line::new();
        line.s("ini-probe").kw("item", item).kw("section", section).kw("key", key);
        let got = Rules::get(section, key, buf);
        match &got {
            Ok(value) => {
                line.kw("result", "ok").kv("len", value.len() as i64).kw("value", value);
            }
            Err(status) => {
                line.kw("result", status_name(*status));
            }
        }
        (line, got.ok())
    }

    fn item(name: &str, section: &str, key: &str) {
        let mut buf = [0u8; BUF];
        let (line, _) = read(name, section, key, &mut buf);
        emit(&line);
    }

    fn start() {
        let house = seat();
        let index = house.map_or(-1, house_index);
        let mut line = Line::new();
        line.s("ini-probe start").kv("index", index);
        if let Err(status) = house {
            line.kw("seat", status_name(status));
        }
        emit(&line);

        item("general", "General", "BuildSpeed");
        item("basic", "Basic", "Name");
        item("missing", "StateCraft", "Missing");
        item("nosection", "NoSuchSection", "Profile");
        item("comment", "StateCraft", "Comment");
        item("empty", "StateCraft", "Empty");
        item("case", "statecraft", "PROFILE");
        item("long", "StateCraft", "Long");

        // An integer key with an illegal value: the bot keeps its default.
        let mut buf = [0u8; BUF];
        let (mut line, value) = read("level", "StateCraft", "Level", &mut buf);
        match value.map(integer) {
            Some(Some(n)) => line.kv("parsed", n),
            Some(None) => line.kw("parsed", "invalid").kv("fallback", 0),
            None => line.kw("parsed", "absent").kv("fallback", 0),
        };
        emit(&line);

        // The shared profile.
        let mut buf = [0u8; BUF];
        let (mut line, shared) = read("profile", "StateCraft", "Profile", &mut buf);
        let shared = shared.and_then(profile);
        line.kw("parsed", shared.unwrap_or("invalid_or_absent"));
        emit(&line);

        // This seat's section, chosen from SeatHouse's index.
        let mut name = Line::new();
        name.s("StateCraft.House").i(index);
        let mut buf = [0u8; BUF];
        let (mut line, own) = read("seat", name.as_str(), "Profile", &mut buf);
        let (used, from) = match own.map(profile) {
            Some(Some(p)) => (p, "seat"),
            Some(None) => (shared.unwrap_or(DEFAULT), "seat_invalid"),
            None => match shared {
                Some(p) => (p, "shared"),
                None => (DEFAULT, "default"),
            },
        };
        line.kw("use", used).kw("from", from);
        emit(&line);
    }

    fn tick() {
        if vera20k_sdk::frame() == 2 {
            item("frame2", "StateCraft", "Profile");
        }
    }

    vera20k_sdk::on_scenario_start!(start);
    vera20k_sdk::on_frame!(tick);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_ignore_case_and_blanks() {
        assert_eq!(profile(" aggressive "), Some("Aggressive"));
        assert_eq!(profile("Turtle"), Some("Turtle"));
        assert_eq!(profile("Bogus"), None);
        assert_eq!(profile(""), None);
    }

    #[test]
    fn integers() {
        assert_eq!(integer(" 7 "), Some(7));
        assert_eq!(integer("-12"), Some(-12));
        assert_eq!(integer("abc"), None);
        assert_eq!(integer("7 ; note"), None);
        assert_eq!(integer("-"), None);
        assert_eq!(integer("99999999999999999999"), None);
    }
}
