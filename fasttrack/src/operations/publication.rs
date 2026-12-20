//! Run both phases on every roster publication, even without new callbacks.
use super::ledger::{Birth, Ledger, Mark};

pub fn sync(
    ledger: &mut Ledger,
    frame: i32,
    owner: u8,
    inspect: impl FnMut(&mut Birth) -> bool,
    distance: impl FnMut(i64, i64) -> Option<i64>,
    nearby: impl Iterator<Item = (i64, i64, i64)> + Clone,
    mut attach: impl FnMut(Birth, Option<Mark>),
) {
    ledger.publish(frame, inspect, distance, &mut attach);
    ledger.infer_visible(owner, frame, nearby, |b, m| attach(b, Some(m)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ops_publication_without_callback_still_checks_vats() {
        let mut ledger = Ledger::EMPTY;
        ledger.refresh(10, 17, 2, 11, 1, 30, 0);
        assert!(ledger.reserve(1, 11, 1));
        ledger.commit(42, 2, 11, 1, 1);
        ledger.birth(21, 7, 30, 42);
        let mut hits = Vec::new();
        for frame in [30, 60, 90] {
            let missing = frame == 60 && ledger.awaiting(22, 11, frame);
            sync(
                &mut ledger,
                frame,
                10,
                |b| {
                    b.ty = 11;
                    b.vats[0] = 99;
                    true
                },
                |_, _| None,
                missing.then_some((22, 11, 99)).into_iter(),
                |b, m| hits.push((frame, b.h, m.unwrap().seq)),
            );
        }
        assert_eq!(hits, [(30, 21, 1), (60, 22, 1)]);
        assert_eq!(ledger.used, 0);
    }
}
