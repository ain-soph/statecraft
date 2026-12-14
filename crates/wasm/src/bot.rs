//! The bot's lifecycle exports. Skeleton: claim the seat from `SeatHouse`,
//! then idle. The engine already gives the seat's house all four
//! `ControlDomains` bits (RFC 0001 section 6j), so the bot writes none.

use statecraft_core::seat::Seat;
use vera20k_sdk::get;
use vera20k_sdk::prelude::*;

use crate::slot::Slot;

struct State {
    seat: Seat,
}

static STATE: Slot<State> = Slot::new(State { seat: Seat::Unread });

/// Runs once, on the first frame, after the seat's house exists (one-time
/// budget of 5,000,000 operations).
fn start() {
    let read = Prop::named("SeatHouse").and_then(|prop| get(Global, prop));
    let seat = Seat::from_read(read);
    STATE.with(|state| state.seat = seat);
    log(match seat {
        Seat::House(_) => "statecraft: seat claimed",
        Seat::Unread | Seat::NoHouse => "statecraft: no seat house, idle",
    });
}

/// Every frame (500,000 operations; DESIGN 2.8 keeps the soft target at
/// 220,000).
fn tick() {
    STATE.with(|state| {
        let Some(_house) = state.seat.house() else {
            return;
        };
        // The layers (DESIGN 2.1) are scheduled here.
    });
}

vera20k_sdk::on_scenario_start!(start);
vera20k_sdk::on_frame!(tick);
