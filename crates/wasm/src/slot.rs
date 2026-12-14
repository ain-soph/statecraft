//! Module-global state without `static mut`.

use core::cell::{Cell, UnsafeCell};

/// One module-global value, borrowed through [`Slot::with`].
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

    /// Runs `f` on the value. A nested call traps (stops the bot) instead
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
