/// Draft conversion for each connected position.
pub const MOST_PER_ZONE: i64 = 4;

pub fn quota(area: i64) -> i64 {
    (area / 2000).clamp(1, MOST_PER_ZONE)
}

#[derive(Debug, PartialEq)]
pub enum Step {
    Inside,
    Wait,
    Leave,
    Reset,
    Enter,
}

pub fn approach(on: bool, guard: bool, installing: bool, d2: i64, age: i32) -> Step {
    if installing && d2 > 9 {
        return Step::Reset;
    }
    if on && guard && installing {
        return Step::Inside;
    }
    if age >= 900 {
        return Step::Reset;
    }
    if installing || on && age > 0 {
        return Step::Wait;
    }
    if on {
        Step::Leave
    } else {
        Step::Enter
    }
}

pub fn stop_targets(tank: i64, bunker: i64) -> [i64; 2] {
    [tank, bunker]
}

pub fn spare(takeable: bool, bound: bool) -> bool {
    takeable && !bound
}

#[derive(Debug, PartialEq)]
pub enum Plan {
    Reserve(usize),
    Train(i64),
    Wait,
}

pub fn prepare(candidate: Option<usize>, factory: Option<i64>) -> Plan {
    match candidate {
        Some(i) => Plan::Reserve(i),
        None => factory.map_or(Plan::Wait, Plan::Train),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_has_a_floor_and_a_cap_per_position() {
        assert_eq!([1200, 3999, 4000, 6000, 12000].map(quota), [1, 1, 2, 3, 4]);
    }

    #[test]
    fn foundation_requires_exit_before_enter() {
        assert_eq!(approach(true, true, false, 2, 0), Step::Leave);
        assert_eq!(approach(false, false, false, 4, 0), Step::Enter);
        assert_eq!(approach(true, false, true, 2, 45), Step::Wait);
    }

    #[test]
    fn installed_is_not_a_spare_even_after_roster_refresh() {
        assert_eq!(approach(true, true, true, 2, 930), Step::Inside);
        assert!(!spare(true, true));
        assert!(!spare(false, false));
    }

    #[test]
    fn distant_install_resets_immediately() {
        assert_eq!(approach(false, false, true, 10, 15), Step::Reset);
        assert_eq!(approach(false, false, false, 4, 900), Step::Reset);
    }

    #[test]
    fn disconnected_yard_requests_its_own_producer() {
        assert_eq!(prepare(None, Some(83)), Plan::Train(83));
        assert_eq!(prepare(None, None), Plan::Wait);
        assert_eq!(prepare(Some(2), Some(83)), Plan::Reserve(2));
    }

    #[test]
    fn train_before_reserving_bunker() {
        assert_eq!(prepare(None, Some(0)), Plan::Train(0));
        assert_eq!(prepare(None, None), Plan::Wait);
        assert_eq!(prepare(Some(7), None), Plan::Reserve(7));
    }

    #[test]
    fn stop_both_ends_of_latch() {
        assert_eq!(stop_targets(42, 99), [42, 99]);
    }
}
