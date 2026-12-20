//! One non-reentrant host boundary. Producers with synchronous results
//! own the cursor and yield only between commands, never inside send.
#[derive(Clone, Copy)]
pub struct Cursor {
    pub next: usize,
}

impl Cursor {
    pub const EMPTY: Self = Self { next: 0 };

    /// Claim one atomic step. A terminal rejection consumes it too.
    pub fn take(&mut self, admitted: bool) -> bool {
        if admitted {
            self.next += 1;
        }
        admitted
    }
}

#[cfg(target_arch = "wasm32")]
#[track_caller]
pub fn room(cost: i32) -> bool {
    let tail = if crate::breaker::dense() { 190_000 } else { 40_000 };
    if !crate::breaker::active() || vera20k_sdk::budget_left() >= cost + tail { return true; }
    crate::breaker::reject_room(core::panic::Location::caller());
    false
}

#[cfg(target_arch = "wasm32")]
pub fn send(me: vera20k_sdk::House, order: &vera20k_sdk::Order) -> vera20k_sdk::Result<()> {
    me.order(order)
}

#[cfg(test)]
#[test]
fn resumption_never_replays_claimed_steps() {
    let mut c = Cursor::EMPTY;
    let mut sent = [0; 3];
    for ok in [true, false, false, true, true] {
        let i = c.next;
        if c.take(ok) {
            sent[i] += 1;
        }
    }
    assert_eq!(sent, [1; 3]);
}

/// A rejected send leaves the original intent available for revalidation.
pub fn accepted<T>(slot: &mut T, value: T, ok: bool) -> bool {
    if ok { *slot = value; }
    ok
}

#[cfg(test)]
#[test]
fn rejected_repair_pack_and_passenger_orders_keep_retry_state() {
    for (before, after) in [(123, 0), (0, 42), (0, 200)] {
        let mut state = before;
        assert!(!accepted(&mut state, after, false));
        assert_eq!(state, before);
        assert!(accepted(&mut state, after, true));
        assert_eq!(state, after);
    }
}
