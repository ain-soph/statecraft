//! Slot actions have no trained model rows yet. Keep the candidate features
//! observable in log builds and use only the rule score in both builds.
use super::*;
use slot::{Action, Head};

fn score(s: usize, frame: i32, q: usize, ty: i64, action: Action, rule: i64, cash: i64, progress: i64, priority: i64) -> i64 {
    let score = rule;
    #[cfg(feature = "play")]
    let _ = (s, q, ty, action, cash, progress, priority);
    #[cfg(not(feature = "play"))]
    Line::new()
        .text("SC slot f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("q", q as i64)
        .kv("ty", ty)
        .kv("action", action as i64)
        .kv("pct", progress)
        .kv("cash", cash)
        .kv("pri", priority)
        .kv("score", score)
        .log();
    let _ = frame;
    score
}

fn cancel(prod: &mut Prod, me: House, q: usize, frame: i32, _action: Action) {
    let [ty, pct, ready, _] = prod.fq[QKIND[q] as usize];
    if order(me, &Order::cancel_production(TypeRef(ty))) {
        prod.cancelled += 1;
        prod.cancel_after[QKIND[q] as usize] = frame.saturating_add(slot::COOLDOWN);
        #[cfg(not(feature = "play"))]
        Line::new()
            .text("SC cancel f=")
            .num(i64::from(frame))
            .kv("q", q as i64)
            .kv("ty", ty)
            .kv("action", _action as i64)
            .kv("pct", pct)
            .kv("ready", ready)
            .kv("cash", prod.money)
            .log();
    }
    let _ = (pct, ready);
}

pub(super) fn manage(
    prod: &mut Prod,
    world: &WorldView,
    me: House,
    s: usize,
    frame: i32,
    qs: &[PQueue; 6],
    bud: i64,
    threatened: bool,
    what: [(u8, i64); 6],
    held: [bool; 2],
    open: [bool; 6],
    shore: bool,
    air: i64,
    raid: i64,
) -> Option<usize> {
    if p().cash_cancel == 0 && p().ready_slot == 0 {
        return None;
    }
    let mut left = bud;
    let mut priority = 0;
    for q in prod_logic::order(qs) {
        let queue = &qs[q];
        let ch = &queue.choice;
        if !ch.decided {
            continue;
        }
        let cost = prod_logic::spent(queue, ch, ch.chosen);
        left -= cost;
        if cost > 0 && ch.chosen == SAVE && left < 0 {
            priority = priority.max(ch.save);
        }
    }
    // An urgent project may already be building when the money runs out.
    if bud < 0 {
        for (h, f) in prod.heads.iter().zip(&prod.fq) {
            if h.ty != 0 && f[2] == 0 && slot::short(prod.money, i64::from(type_info(h.ty).cost), f[1]) {
                priority = priority.max(h.priority);
            }
        }
    }
    let mut best = (0, None);
    for (q, &kind) in QKIND.iter().enumerate() {
        let k = kind as usize;
        let h = prod.heads[k];
        let [ty, pct, ready, waiting] = prod.fq[k];
        if ty == 0 || (q < 2 && (prod.hold[k] != 0 || ty == prod.wall_ty || ty == prod.post_build.0)) {
            continue;
        }
        let progress = if ready != 0 { 100 } else { pct.clamp(0, 100) };
        #[cfg(not(feature = "play"))]
        if priority > 0 {
            Line::new()
                .text("SC funding f=")
                .num(i64::from(frame))
                .kv("q", q as i64)
                .kv("head", h.ty)
                .kv("ty", ty)
                .kv("pri", h.priority)
                .kv("need", priority)
                .kv("wait", waiting)
                .kv("pct", progress)
                .kv("cash", prod.money)
                .log();
        }
        if h.reserve {
            let need = if held[q] { 0 } else { what[q].1 };
            let urgent = if q == 1 { threatened } else { prod.power_out < prod.power_drain };
            let action = h.release(urgent, need);
            let rule = if action == Action::Deploy { 1 } else { 0 };
            let deploy = score(s, frame, q, ty, Action::Deploy, rule, bud, progress, priority);
            let yield_slot = action == Action::Yield || (q == 0 && shore);
            if yield_slot
                && frame >= prod.cancel_after[k]
                && score(s, frame, q, ty, Action::Yield, 1, bud, progress, priority) > deploy.max(0)
            {
                cancel(prod, me, q, frame, Action::Yield);
                return Some(q);
            }
            if deploy > 0 {
                prod.heads[k].reserve = false;
                prod.heads[k].priority = if q == 0 { 90 } else { 85 };
                if ready != 0 {
                    request_place(prod, world, me, kind, frame);
                }
                continue;
            }
        }
        // Queued includes the active object. A waiting copy could consume the cancel.
        if p().cash_cancel != 0
            && priority > 0
            && !(q == 1 && threatened)
            && h.refundable(priority, progress, waiting > 1, frame, prod.cancel_after[k])
        {
            let value = score(s, frame, q, ty, Action::Refund, priority - h.priority, bud, progress, priority);
            if value > best.0 {
                best = (value, Some(q));
            }
        }
    }
    if let Some(q) = best.1 {
        cancel(prod, me, q, frame, Action::Refund);
        return Some(q);
    }
    if p().ready_slot == 0 || spend::holding(s) {
        return None;
    }
    for q in [1, 0] {
        let ty = prod.cheap[q];
        if !open[q]
            || frame < prod.cancel_after[q]
            || ty == 0
            || prod.hold[q] != 0
            || what[q].1 != 0
            || qs[q].bought().is_some()
            || (q == 0 && shore)
            || (q == 1 && threatened)
        {
            continue;
        }
        let c = class(ty);
        let cost = i64::from(c.cost);
        if !slot::affordable(left, cost) || prod.blocked_until[c.role as usize] > frame {
            continue;
        }
        if q == 1 && tower_capped(ty, 0, world, air, raid) {
            continue;
        }
        if score(s, frame, q, ty, Action::Stock, 1, left, 0, priority) > 0 && order(me, &Order::queue_production(TypeRef(ty))) {
            prod.heads[q] = Head {
                ty,
                priority: 0,
                reserve: true,
            };
            left -= cost;
        }
    }
    None
}
