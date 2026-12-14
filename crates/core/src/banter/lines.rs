//! The line pools, one per (trigger, condition, escalation step), Chinese
//! and English. Only the lines the user settled (BANTER.md "已定台词",
//! "用户已认可（12-06）", "用户追加（12-06）", "用户反馈（12-06 再次）" and
//! the v3 lines marked as the user's) are in, word for word; the
//! orchestrator's drafts are not. English pools wait for the translation.
//! An empty pool makes its trigger silent (`Outcome::NoPool`).
//!
//! When filling:
//! - put the user's own lines first and set `lead` to their number (they
//!   are preferred while unsaid);
//! - an escalation chain is one pool per step (`step` 0 = first
//!   occurrence); a chain with fewer written steps than the trigger's
//!   `steps` stays on its last written step;
//! - the said record is by text and shared: a line in two pools is said
//!   at most once per match, whichever pool says it first;
//! - chat emoticons such as `[委屈]` are plain text;
//! - a line's UTF-8 text must fit the log line (about 200 bytes) while the
//!   output still falls back to the log.

use super::logic::Pool;
use super::triggers::*;

const E: &[&str] = &[];

const fn pool(trigger: u8, cond: u8, step: u8) -> Pool {
    Pool { trigger, cond, step, lead: 0, zh: E, en: E }
}

/// A pool of the user's own lines (all lead).
const fn user(trigger: u8, cond: u8, step: u8, zh: &'static [&'static str]) -> Pool {
    Pool { trigger, cond, step, lead: zh.len() as u8, zh, en: E }
}

/// "你别，轻点，疼[委屈][哭哭]": heavy attack on our base and a
/// superweapon aimed at us (the said record lets it out once).
const OUCH: &str = "你别，轻点，疼[委屈][哭哭]";
/// Low power, both tiers.
const POWER_LOVE: &str = "电厂没了，基地开始用爱发电，电压不稳定。";
/// An enemy aircraft shot down, Kirov or not.
const FALL_FAST: &str = "你飞过来要三分钟，掉下来只要三秒[得意]";
/// Lines meant to be in two pools.
#[cfg(test)]
const SHARED: &[&str] = &[OUCH, POWER_LOVE, FALL_FAST];

pub static POOLS: &[Pool] = &[
    // 用户审阅模型候选（12-06）定稿 "开局放大话"（用户改定）.
    user(T_OPENING, 0, 0, &["你基地选址不错，适合当你的坟头。"]),
    // 同上 "开局第一次交火".
    user(T_FIRST_CONTACT, 0, 0, &["我们的第一次，有点疼[捂脸]"]),
    // 已定台词 "敌方造基洛夫", three air-defense tiers.
    user(T_ENEMY_KIROV, AA_ENOUGH, 0, &["我军固若金汤，蛐蛐基洛夫弹指可破！"]),
    user(T_ENEMY_KIROV, AA_CAN_FIX, 0, &["坏啦，我防空好像不太够……呜啊啊啊，还好我有钱，赶紧补防空！"]),
    user(T_ENEMY_KIROV, AA_CANNOT_FIX, 0, &[
        "基洛夫要来了吗？我造不出来防御，我完蛋了……",
        "基洛夫来了，我的防空还在砍一刀，就差最后 0.01%。",
        "基洛夫？我连爱国者都买不起，只能爱国了。",
        "基洛夫来了，我的防空方案叫《目送》。",
    ]),
    // 已定 "我方造基洛夫".
    user(T_OWN_KIROV, 0, 0, &["基洛夫要来咯～人类小子能防得住吗？", "基洛夫要来咯，哇嘎嘎嘎嘎嘎嘎！"]),
    // 已定 "基洛夫开始投弹".
    user(T_KIROV_BOMBING, 0, 0, &["蹦～蹦～炸～弹！", "要和可莉一起去炸鱼吗？"]),
    // 已定 "空袭得手", two tiers.
    user(T_AIR_STRIKE_HIT, HIT_NO_AA, 0, &["你多少花点钱修个防空尊重一下我呢？"]),
    user(T_AIR_STRIKE_HIT, HIT_AA_BYPASSED, 0, &["你的防空就像那个马其顿，不对，马奇诺防线！"]),
    // 已定 "我方间谍偷到钱".
    user(T_SPY_STOLE, 0, 0, &["老板年轻帅气又有钱，不如分我一半。"]),
    // 已定 "敌方间谍死亡".
    user(T_ENEMY_SPY_DIED, 0, 0, &["间谍想偷我？你把我当鶸智？"]),
    // 已定 "打掉敌方矿车".
    user(T_ENEMY_HARV_KILLED, 0, 0, &["看好你的牛牛，那对你很重要。"]),
    // 已定 "我方矿车被打掉".
    user(T_OWN_HARV_LOST, 0, 0, &["哦不，我的牛牛！你还我牛！"]),
    // 已定 "低战损突破".
    user(T_BREAKTHROUGH, 0, 0, &["我部畅通无阻，畅通无阻！"]),
    // 已定 "大败撤退".
    user(T_ROUTED, 0, 0, &["败了，我军败了！"]),
    // 用户已认可 "部队攻入对方基地".
    user(T_ENTERED_BASE, 0, 0, &["小夫，我要进来啦！（震声）[好色][好色][好色]"]),
    // v3 "基地正被猛攻", the user's two lines.
    user(T_BASE_ATTACKED, 0, 0, &["哇啊啊啊，怎么办呀！！！！", OUCH]),
    // 12-06 定稿 "守住一波进攻".
    user(T_WAVE_HELD, 0, 0, &["就这？我还以为你要拆我基地呢。", "这波是来送经验的吧？谢谢老板！[比心]"]),
    // v3 "快输了 / 失去最后建造场", the user's line.
    user(T_LOST_LAST_YARD, 0, 0, &["我们完蛋了（失去高光）"]),
    // 12-06 定稿 "停电"; the Tesla coil line only for a Soviet house.
    user(T_LOW_POWER, POWER_ANY, 0, &[POWER_LOVE]),
    user(T_LOW_POWER, POWER_SOVIET, 0, &[POWER_LOVE, "停电了，我的磁暴线圈现在是个艺术品。"]),
    // v3 "敌方核弹井建成" (用户改定).
    user(T_ENEMY_NUKE, 0, 0, &["核弹？不要不要不要，太大了，会死掉的[惊恐]"]),
    // 用户已认可 "敌方天气控制器".
    user(T_ENEMY_WEATHER, 0, 0, &["今日天气：晴转闪电风暴，局部地区有我。"]),
    pool(T_ENEMY_SW_OTHER, 0, 0),
    // 用户已认可 "我方核弹即将就绪".
    user(T_OWN_SW_READY, SW_NUKE, 0, &["大的要来咯～"]),
    pool(T_OWN_SW_READY, SW_WEATHER, 0),
    pool(T_OWN_SW_READY, SW_OTHER, 0),
    pool(T_MIND_CONTROLLED, 0, 0),
    // v3 "占领/心控对方基地车" (用户改定).
    user(T_CAPTURED_ENEMY, 0, 0, &["你的基地车好可爱，我收下啦～[比心]"]),
    // 12-06 定稿 "对方一直出同一种兵", by type (no other type speaks).
    user(T_ENEMY_UNIT_SPAM, SPAM_APOC, 0, &["你是开天启批发市场的？"]),
    user(T_ENEMY_UNIT_SPAM, SPAM_KIROV, 0, &["基洛夫第几艘了？天上都该限号了。"]),
    // 用户追加 "对方矿车很多".
    user(T_ENEMY_MANY_HARV, 0, 0, &["你怎么那么多牛牛？我只许每个人有一个牛牛！"]),
    // 12-06 定稿 "长时间僵持".
    user(T_STALEMATE, 0, 0, &["我们这样打下去，是不是该领证了？"]),
    // 12-06 定稿 "盟友支援" (its detector is still TODO).
    user(T_ALLY_SUPPORT, 0, 0, &["兄弟你一来，我从绝望直接跳到嚣张[得意]"]),
    // 12-06 定稿 "赢" (no line for a loss yet).
    user(T_VICTORY, 0, 0, &["快，把刚才我挨打那段剪掉。", "结束得太快，我的狠话还剩一半没说[捂脸]"]),
    pool(T_DEFEAT, 0, 0),
    // 用户反馈（12-06 再次）"我方被基洛夫轰炸".
    user(T_KIROV_BOMBED, 0, 0, &["别炸了别炸了[哭哭]，我叫你别炸了！你耳龙吗？"]),
    // 用户已认可 "被偷袭得手" chain, then the user's "第二次了" chain.
    user(T_BASE_RAIDED, 0, 0, &["年轻人不讲武德，来骗！来偷袭！"]),
    user(T_BASE_RAIDED, 0, 1, &["大意了，没有闪。"]),
    user(T_BASE_RAIDED, 0, 2, &["喂喂，你这是第二次了！"]),
    user(T_BASE_RAIDED, 0, 3, &["我说再一再二没有再三再四。"]),
    user(T_BASE_RAIDED, 0, 4, &["你可真把我惹着急了！"]),
    user(T_BASE_RAIDED, 0, 5, &["兔子急了也会吃草！"]),
    // v3 "被超武打中" (the user's line).
    user(T_HIT_BY_SW, 0, 0, &[OUCH]),
    // 用户追加 "我方闪电风暴落下".
    user(T_OWN_STORM, 0, 0, &["关灯咯～", "看我电死你！！"]),
    // 12-06 定稿 "击落敌方基洛夫/飞机".
    user(T_SHOT_DOWN, DOWN_PLANE, 0, &[FALL_FAST]),
    Pool { lead: 1, ..user(T_SHOT_DOWN, DOWN_KIROV, 0, &["基洛夫下来啦，快递已签收，差评：太脆了，申请仅退款。", FALL_FAST]) },
    // 12-06 定稿 "我方占领对方建筑"（用户改定）.
    user(T_CAPTURED_BLD, 0, 0, &["工程师：我来了，我看见，我占领。"]),
    // 12-06 定稿 "谭雅拆家".
    user(T_TANYA, 0, 0, &["她游过来了！谁能管管水里那个女人！"]),
    // 12-06 定稿 "对方开铁幕"（用户写）.
    user(T_ENEMY_CURTAIN, 0, 0, &["你能不能别整天缩在你那b铁幕的壳里当乌龟？真下头。"]),
];

#[cfg(test)]
mod tests {
    extern crate std;
    use super::super::logic::{MAX_POOLS, MAX_TRIGGERS};
    use super::*;

    #[test]
    fn table_is_consistent() {
        assert!(TRIGGER_COUNT <= MAX_TRIGGERS && POOLS.len() <= MAX_POOLS);
        for (i, t) in TRIGGERS.iter().enumerate() {
            assert!(!t.basis.is_empty() && t.conds >= 1 && t.steps >= 1, "{}", t.name);
            assert!(TRIGGERS[..i].iter().all(|o| o.name != t.name), "duplicate {}", t.name);
            for c in 0..t.conds {
                for s in 0..t.steps {
                    let n = POOLS.iter().filter(|p| p.trigger as usize == i && p.cond == c && p.step == s).count();
                    assert_eq!(n, 1, "{} cond {c} step {s}: one pool each", t.name);
                }
            }
        }
        for p in POOLS {
            let t = &TRIGGERS[p.trigger as usize];
            assert!(p.cond < t.conds && p.step < t.steps, "{}", t.name);
        }
    }

    #[test]
    fn lines_fit_and_are_unique() {
        for lang in 0..2u8 {
            for p in POOLS {
                let all = p.lines(lang);
                for (i, l) in all.iter().enumerate() {
                    assert!(!l.trim().is_empty() && l.len() <= 200, "{l}");
                    assert!(!all[..i].contains(l), "duplicate line {l}");
                }
            }
            // A line in two pools only where meant (the said record lets
            // it out once).
            let all: std::vec::Vec<&str> = POOLS.iter().flat_map(|p| p.lines(lang).iter().copied()).collect();
            for (i, l) in all.iter().enumerate() {
                assert!(SHARED.contains(l) || !all[..i].contains(l), "line in two pools {l}");
            }
            for p in POOLS {
                assert!(usize::from(p.lead) <= p.lines(lang).len() || p.lines(lang).is_empty());
            }
        }
    }

    /// Every Chinese line is the user's text as BANTER.md has it, word for
    /// word (quoted there in “…”).
    #[test]
    fn lines_are_banter_md_verbatim() {
        let spec = include_str!("../../../../BANTER.md");
        for p in POOLS {
            for l in p.zh {
                let quoted = std::format!("“{l}”");
                assert!(spec.contains(&quoted), "not in BANTER.md: {l}");
            }
        }
    }
}
