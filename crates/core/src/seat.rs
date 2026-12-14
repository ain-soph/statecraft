//! Which house this bot plays (DESIGN 2.3, RFC 0001 section 6j).
//!
//! One instance plays one seat. The engine names it in the global property
//! `SeatHouse` once the houses exist; the bot reads it in
//! `on_scenario_start` and never scans other houses for seats to claim.
//! `SeatHouse` reads 0 when the bot plays no house.

/// The bot's seat as read from `SeatHouse`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Seat {
    /// Not read yet: before `on_scenario_start`.
    Unread,
    /// The bot plays this house (the engine's raw reference, never 0).
    House(i64),
    /// The read failed or gave 0: the bot plays no house and stays idle.
    NoHouse,
}

impl Seat {
    /// The seat from one `SeatHouse` read: its value, or the failed status.
    pub fn from_read<E>(read: Result<i64, E>) -> Self {
        match read {
            Ok(house) if house != 0 => Self::House(house),
            _ => Self::NoHouse,
        }
    }

    /// The house this bot plays, if any.
    pub fn house(self) -> Option<i64> {
        match self {
            Self::House(house) => Some(house),
            Self::Unread | Self::NoHouse => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUSE_3: i64 = 1 << 47 | 3;

    #[test]
    fn a_nonzero_read_is_the_seat() {
        assert_eq!(Seat::from_read::<()>(Ok(HOUSE_3)), Seat::House(HOUSE_3));
        assert_eq!(Seat::from_read::<()>(Ok(HOUSE_3)).house(), Some(HOUSE_3));
    }

    #[test]
    fn zero_means_no_house() {
        assert_eq!(Seat::from_read::<()>(Ok(0)), Seat::NoHouse);
        assert_eq!(Seat::NoHouse.house(), None);
    }

    #[test]
    fn a_failed_read_means_no_house() {
        assert_eq!(Seat::from_read(Err("NotFound")), Seat::NoHouse);
    }

    #[test]
    fn unread_plays_nothing() {
        assert_eq!(Seat::Unread.house(), None);
    }
}
