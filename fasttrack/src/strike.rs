//! ft/e-macro (FASTTRACK lane E, weakness 1 of watch-v0): the main army
//! either defends or attacks (user 12-19).
//!
//! watch-v0: zero main attacks in both games. The home guard was sized by
//! the enemy value able to reach the base - on XMP08T2 that is the whole
//! enemy army - so home took 60% of the army, raids 24% and the attack
//! 16%; that slice then needed Lanchester odds of 158% against the
//! enemy's whole mobile army plus defenses (odds 0-20%), and once overall
//! inferior the attack's share went to 0.
//!
//! Posture: the army stays home (HOLD: the r6 shares; early money goes
//! into the economy, user 12-19) until a strike is due, then STRIKE: the
//! home keeps `strike_home_pct` (its tanks, the D lane's guard), raids a
//! little, and the rest is the main attack, launched at `strike_need_pct`
//! odds. A strike is due from `strike_from` when the army is level with
//! the strongest enemy army (`strike_ratio_pct`), or in a counter window:
//! the enemy army just lost `counter_drop_pct` of its recent peak (it broke
//! on our defense) and ours is at least `counter_ratio_pct` of what is
//! left. It ends when the attack comes home after a sortie, when no launch
//! came within `strike_wait` frames, or when the base is in danger; then
//! `strike_cooldown` frames of HOLD.

use crate::operations::{OP_ATTACK, Ops};
use crate::params::p;
use crate::perception::WorldView;
use crate::strategy::{NORMAL, Strategy};
use crate::util::Line;

/// ft/d3-anticipate: frames after a repelled attack the counter window
/// stays open.
const REPEL_WINDOW: i32 = 600;

/// SDK-free: whether a strike is due.
pub fn strike_due(own_army: i64, en_army: i64, en_peak: i64, ratio_pct: i64, drop_pct: i64, counter_ratio_pct: i64) -> (bool, bool) {
    let level = own_army * 100 >= en_army * ratio_pct;
    let counter = en_peak > 0 && en_army * 100 <= en_peak * (100 - drop_pct) && own_army * 100 >= en_army * counter_ratio_pct;
    (level || counter, counter && !level)
}

/// SDK-free: the opponent is ahead in economy (its base value past
/// `base_pct` of ours, or its army past `army_pct` of ours).
pub fn enemy_ahead(own_base: i64, en_base: i64, own_army: i64, en_army: i64, base_pct: i64, army_pct: i64) -> bool {
    en_base * 100 > own_base * base_pct || en_army * 100 > own_army.max(1) * army_pct
}

/// SDK-free: the turtle can end: our main units are out (army at least
/// `army_pct` of the enemy's) and the exchange is made (kill value at
/// least `trade_pct` of loss value, with at least `min_kills` killed).
pub fn turtle_done(own_army: i64, en_army: i64, kills: i64, losses: i64, army_pct: i64, trade_pct: i64, min_kills: i64) -> bool {
    own_army * 100 >= en_army * army_pct && kills >= min_kills && kills * 100 >= losses.max(1) * trade_pct
}

/// Updates the posture and, in STRIKE, the shares (called by the strategy
/// after its own shares, before the budgets).
pub fn posture(st: &mut Strategy, world: &WorldView, ops: &mut Ops, frame: i32, seat: usize) {
    let p = p();
    let en_army = world.enemies[..world.enemies_len].iter().map(|e| e.army_value).max().unwrap_or(0);
    // Recent peak of the enemy army: decays 1% a think.
    st.en_peak = (st.en_peak * 99 / 100).max(en_army);
    // TURTLE (user 12-19, inbox 10): against an opponent ahead in economy
    // (Brutal has an economy bonus and extra money) do not race it: defend
    // at a low loss rate and tech up to the main units; expand and attack
    // (inbox 7) once the army stands and the exchange is made.
    let en_base = world.enemies[..world.enemies_len].iter().map(|e| e.base_value).max().unwrap_or(0);
    let (kills, losses) = ops.ops.iter().fold((0i64, 0i64), |a, o| (a.0 + o.kills, a.1 + o.losses));
    if st.turtle {
        // Ends when the army stands and the exchange is made, or after
        // `turtle_most` frames (mid game: income is high, build and go).
        if frame - st.turtle_since >= p.turtle_most || frame - st.turtle_since >= p.turtle_min && turtle_done(world.army_value, en_army, kills, losses, i64::from(p.turtle_exit_army_pct), i64::from(p.turtle_exit_trade_pct), i64::from(p.turtle_exit_kills)) {
            st.turtle = false;
            Line::new()
                .text("SC: seat ")
                .num(seat as i64)
                .text(" frame ")
                .num(i64::from(frame))
                .text(" turtle over")
                .kv("army", world.army_value)
                .kv("enemy_army", en_army)
                .kv("kills", kills)
                .kv("losses", losses)
                .log();
        }
    } else if p.turtle != 0 && frame >= p.turtle_from && frame < p.turtle_until && enemy_ahead(world.base_value, en_base, world.army_value, en_army, i64::from(p.turtle_base_pct), i64::from(p.turtle_army_pct)) {
        st.turtle = true;
        st.turtle_since = frame;
        st.turtles += 1;
        Line::new()
            .text("SC: seat ")
            .num(seat as i64)
            .text(" frame ")
            .num(i64::from(frame))
            .text(" turtle")
            .kv("base", world.base_value)
            .kv("enemy_base", en_base)
            .kv("army", world.army_value)
            .kv("enemy_army", en_army)
            .log();
    }
    let attack = &ops.ops[OP_ATTACK as usize];
    if st.strike {
        let sortie_over = attack.launches > st.strike_launches && !attack.launched;
        let stale = attack.launches == st.strike_launches && frame - st.strike_since > p.strike_wait;
        let danger = st.level > NORMAL && !attack.launched;
        if sortie_over || stale || danger {
            st.strike = false;
            st.strike_until = frame + p.strike_cooldown;
            Line::new()
                .text("SC: seat ")
                .num(seat as i64)
                .text(" frame ")
                .num(i64::from(frame))
                .text(" strike over")
                .kv("launched", i64::from(attack.launches - st.strike_launches))
                .kv("why", if sortie_over { 0 } else if stale { 1 } else { 2 })
                .log();
        }
    } else if frame >= p.strike_from && frame >= st.strike_until && st.level == NORMAL && world.army_value > 0 {
        let (due, counter) = strike_due(world.army_value, en_army, st.en_peak, i64::from(p.strike_ratio_pct), i64::from(p.counter_drop_pct), i64::from(p.counter_ratio_pct));
        // ft/d3-anticipate: an incoming attack just broke on our cover and
        // backs off (`operations::anticipate`): a counter window too.
        let repelled = st.repel_frame > 0
            && frame - st.repel_frame <= REPEL_WINDOW
            && world.army_value * 100 >= en_army * i64::from(p.counter_ratio_pct);
        let (due, counter) = (due || repelled, counter || (repelled && !due));
        // Turtling: counter strikes only.
        if due && (counter || !st.turtle) {
            st.strike = true;
            st.strike_since = frame;
            st.strike_launches = attack.launches;
            st.strikes += 1;
            st.counters += i32::from(counter);
            Line::new()
                .text("SC: seat ")
                .num(seat as i64)
                .text(" frame ")
                .num(i64::from(frame))
                .text(" strike")
                .text(if counter { " (counter)" } else { " (level)" })
                .kv("army", world.army_value)
                .kv("enemy_army", en_army)
                .kv("enemy_peak", st.en_peak)
                .log();
        }
    }
    if st.strike {
        let home = i32::max(p.strike_home_pct, 0).min(100);
        let harass = st.harass_pct.min(p.strike_harass_pct).min(100 - home);
        st.home_pct = home;
        st.harass_pct = harass;
        st.attack_pct = 100 - home - harass;
    }
}
