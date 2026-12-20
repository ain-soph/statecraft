//! The one place a line leaves the module. The engine's seat-speech call
//! is being built upstream (another agent; name so far
//! `say(house, audience, text)`). Until it is in the SDK this module
//! builds against, every line goes to the module log; when it lands, call
//! it here and keep the log line as the fallback for an error.

use crate::util::Line;

use super::logic::Audience;

pub fn say(frame: i32, seat: usize, house: i64, audience: Audience, trigger: &str, step: u8, text: &str) {
    // TODO(say API): once the SDK has it, e.g.
    //     if vera20k_sdk::say(House(house), audience_code, text).is_ok() { return; }
    // (audience_code: all players / allies only, per the final interface).
    let _ = house;
    // ft/main F2: the play build's chat shows the line's words only (the
    // engine prefixes the bot's file and seat).
    #[cfg(feature = "play")]
    {
        let _ = (frame, seat, trigger, step);
        match audience {
            Audience::All => Line::new(),
            Audience::Allies => Line::new().text("(to allies) "),
        }
        .text(text)
        .say();
    }
    #[cfg(not(feature = "play"))]
    Line::new()
        .text("SC banter f=")
        .num(i64::from(frame))
        .kv("seat", seat as i64)
        .text(match audience {
            Audience::All => " to=all",
            Audience::Allies => " to=allies",
        })
        .text(" ")
        .text(trigger)
        .kv("step", i64::from(step))
        .text(": ")
        .text(text)
        .say();
}
