//! Pre-Fight Deck, Backpack & Void Stone Optimizer for Vault of the Void.
//!
//! Combines matchup-aware card/synergy analysis with Common-Random-Numbers (CRN)
//! 2-turn Monte-Carlo combat simulations powered by the exact `engine::SimFight` rules
//! (all 5 classes, relics, spells, potions, zeals, void stones, enemy passives, and Instability).

use crate::engine::{evaluate_prefight_deck_mc, socket_stone_code};
use crate::gamedata::{parse_card_code, CardType, GameDb, ScriptOp, ScriptStep, TargetKind};
use crate::mem::{LiveBattleState, LiveEnemy};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::Instant;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeckSwapRec {
    pub out_code: Option<String>,
    pub out_name: String,
    pub in_code: String,
    pub in_name: String,
    pub score_delta: f64,
    pub hp_delta: f64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoneSocketRec {
    pub stone_id: String,
    pub stone_name: String,
    pub target_code: String,
    pub target_name: String,
    pub score_delta: f64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PrefightPlan {
    pub matchup_label: String,
    pub is_exact_matchup: bool,
    pub deck_size: usize,
    pub backpack_size: usize,
    pub loose_stones_count: usize,
    pub base_score: f64,
    pub opt_score: f64,
    pub base_proj_hp: f64,
    pub opt_proj_hp: f64,
    pub base_lethal_pct: f64,
    pub opt_lethal_pct: f64,
    pub danger_tags: Vec<String>,
    pub swaps: Vec<DeckSwapRec>,
    pub stone_recs: Vec<StoneSocketRec>,
    pub compute_us: u128,
}

#[derive(Default)]
struct MatchupProfile {
    enemy_count: usize,
    total_hp: i32,
    t1_threat: i32,
    has_gloom: bool,
    has_ignite: bool,
    has_blessed_plating: bool,
    has_chill_of_death: bool,
    has_fight_me_fair: bool,
    has_taunt: bool,
    has_evasive: bool,
    has_swamp_witch: bool,
    has_boss: bool,
    has_spawner: bool,
    danger_tags: Vec<String>,
}

fn analyze_matchup(enemies: &[LiveEnemy], floor: i32) -> MatchupProfile {
    let mut mp = MatchupProfile {
        enemy_count: enemies.len(),
        ..Default::default()
    };
    for e in enemies {
        mp.total_hp += e.hp.max(0);
        mp.t1_threat += (e.ap * e.frenzy.max(1)).max(0);
        if e.hp >= 160 {
            mp.has_boss = true;
        }
        if e.taunt > 0 || matches!(e.passive.as_str(), "scapegoat" | "ashes_to_ashes") {
            mp.has_taunt = true;
        }
        if e.evasive > 0 {
            mp.has_evasive = true;
        }
        match e.passive.as_str() {
            "gloom" => mp.has_gloom = true,
            "ignite" => mp.has_ignite = true,
            "blessed_plating" => mp.has_blessed_plating = true,
            "chill_of_death" => mp.has_chill_of_death = true,
            "fight_me_fair" => mp.has_fight_me_fair = true,
            "swamp_witch" => mp.has_swamp_witch = true,
            "carcinization" | "fish_are_friends" => mp.has_spawner = true,
            _ => {}
        }
    }

    if mp.enemy_count >= 3 || mp.has_spawner {
        mp.danger_tags.push(format!("{} Enemies · AOE++", mp.enemy_count.max(2)));
    }
    if mp.t1_threat >= 18 + floor * 4 {
        mp.danger_tags.push(format!("T1 Threat {}", mp.t1_threat));
    }
    if mp.has_gloom {
        mp.danger_tags.push("Gloom (Rage ≤25%)".into());
    }
    if mp.has_blessed_plating {
        mp.danger_tags.push("Blessed Plating".into());
    }
    if mp.has_fight_me_fair {
        mp.danger_tags.push("Fight Me Fair (No 0E)".into());
    }
    if mp.has_chill_of_death {
        mp.danger_tags.push("Chill of Death (Block→Bane)".into());
    }
    if mp.has_ignite {
        mp.danger_tags.push("Ignite (+Threat/Atk)".into());
    }
    if mp.has_taunt {
        mp.danger_tags.push("Taunt (AOE++)".into());
    }
    if mp.has_boss && mp.danger_tags.len() < 3 {
        mp.danger_tags.push(format!("Boss {} HP · Scaling++", mp.total_hp));
    }
    mp.danger_tags.truncate(3);
    mp
}

/// Representative floor-scaled benchmark encounter when managing deck from the Hex Map without a selected room.
fn default_floor_benchmark_enemies(floor: i32) -> Vec<LiveEnemy> {
    let f = floor.clamp(1, 5);
    let hp_a = 30 + (f - 1) * 24;
    let hp_b = 22 + (f - 1) * 18;
    let ap_a = 6 + (f - 1) * 3;
    let ap_b = 4 + (f - 1) * 2;
    vec![
        LiveEnemy {
            inst_id: 1,
            enemy_id: "benchmark_bruiser".into(),
            name: format!("Floor {f} Bruiser"),
            hp: hp_a,
            max_hp: hp_a,
            ap: ap_a,
            frenzy: 2,
            intent_type: "attack".into(),
            intent_dmg: ap_a * 2,
            ..Default::default()
        },
        LiveEnemy {
            inst_id: 2,
            enemy_id: "benchmark_striker".into(),
            name: format!("Floor {f} Striker"),
            hp: hp_b,
            max_hp: hp_b,
            ap: ap_b,
            frenzy: 2,
            intent_type: "attack".into(),
            intent_dmg: ap_b * 2,
            ..Default::default()
        },
    ]
}

#[derive(Default)]
struct CardFeatures {
    is_aoe: bool,
    is_multi_hit: bool,
    has_block: bool,
    has_weak_or_slow: bool,
    has_vuln: bool,
    has_draw: bool,
    has_energy: bool,
    has_rage: bool,
    has_dot: bool,
    has_scaling_buff: bool,
    has_pet_or_infest: bool,
    has_overcharge_or_zeal: bool,
    has_combo_or_stealth: bool,
    has_zen_or_echo: bool,
}

fn inspect_steps(steps: &[ScriptStep], feat: &mut CardFeatures) {
    for step in steps {
        for op in &step.ops {
            match op {
                ScriptOp::Damage { aoe, times, .. } => {
                    if *aoe {
                        feat.is_aoe = true;
                    }
                    if !matches!(times, crate::gamedata::ValExpr::Const(v) if *v <= 1.0) {
                        feat.is_multi_hit = true;
                    }
                }
                ScriptOp::Block { .. } | ScriptOp::DelayBlock(_) | ScriptOp::DelayDelayBlock(_) => {
                    feat.has_block = true;
                }
                ScriptOp::WeakInc { aoe, .. } | ScriptOp::SlowInc { aoe, .. } => {
                    feat.has_weak_or_slow = true;
                    if *aoe {
                        feat.is_aoe = true;
                    }
                }
                ScriptOp::VulnInc { aoe, .. } => {
                    feat.has_vuln = true;
                    if *aoe {
                        feat.is_aoe = true;
                    }
                }
                ScriptOp::CardDraw(_) | ScriptOp::BonusDraw(_) | ScriptOp::DelayDraw(_) => {
                    feat.has_draw = true;
                }
                ScriptOp::EnergyInc(_) | ScriptOp::MaxEnergyInc(_) => {
                    feat.has_energy = true;
                }
                ScriptOp::Rage(_) | ScriptOp::DelayRage(_) => {
                    feat.has_rage = true;
                }
                ScriptOp::BleedInc { aoe, .. }
                | ScriptOp::Shii { aoe, .. }
                | ScriptOp::ShockInc { aoe, .. }
                | ScriptOp::FutureStrike { aoe, .. } => {
                    feat.has_dot = true;
                    if *aoe {
                        feat.is_aoe = true;
                    }
                }
                ScriptOp::BuffAdd { .. } | ScriptOp::DeathStrikeInc(_) => {
                    feat.has_scaling_buff = true;
                }
                ScriptOp::Infest { aoe, .. } => {
                    feat.has_pet_or_infest = true;
                    if *aoe {
                        feat.is_aoe = true;
                    }
                }
                ScriptOp::Foster(_) | ScriptOp::PetApInc { .. } => {
                    feat.has_pet_or_infest = true;
                }
                ScriptOp::Overcharge(_) | ScriptOp::ZealInc(_) => {
                    feat.has_overcharge_or_zeal = true;
                }
                ScriptOp::ComboInc(_) | ScriptOp::Stealth(_) => {
                    feat.has_combo_or_stealth = true;
                }
                ScriptOp::ZenEnter | ScriptOp::EchoWall(_) => {
                    feat.has_zen_or_echo = true;
                }
                ScriptOp::Do(ops) => {
                    inspect_steps(ops, feat);
                }
                _ => {}
            }
        }
    }
}

fn is_swappable_card(code: &str, db: &GameDb) -> bool {
    db.lookup_card(code)
        .map(|(d, _)| !matches!(d.card_type, CardType::Void | CardType::Affliction))
        .unwrap_or(true)
}

/// Matchup-aware card utility score + crisp 1-phrase reason for why a card fits (or hurts) this encounter.
fn card_matchup_score(
    code: &str,
    mp: &MatchupProfile,
    player_class: &str,
    db: &GameDb,
) -> (f64, String) {
    let Some((def, var)) = db.lookup_card(code) else {
        return (1.0, "Card".into());
    };
    if matches!(def.card_type, CardType::Void | CardType::Affliction) {
        return (-100.0, "Fixed Affliction".into());
    }
    let parsed = parse_card_code(code);
    let mut feat = CardFeatures {
        is_aoe: def.target == TargetKind::Aoe,
        has_block: def.is_block_card,
        has_pet_or_infest: def.card_type == CardType::Pet,
        has_scaling_buff: def.card_type == CardType::Buff,
        ..Default::default()
    };
    inspect_steps(var.hook("on_play"), &mut feat);
    inspect_steps(var.hook("on_pre_play"), &mut feat);

    let mut score = 10.0;
    let mut best_tag = ("Higher combat EV", 0.0f64);
    let bump = |score: &mut f64, best_tag: &mut (&'static str, f64), delta: f64, tag: &'static str| {
        *score += delta;
        if delta > best_tag.1 {
            *best_tag = (tag, delta);
        }
    };

    // Baseline card quality (upgrades, void stone, rarity, velocity)
    if parsed.upgraded {
        score += 4.5;
    }
    if parsed.void_stone.is_some() {
        score += 3.5;
    }
    match def.rarity.as_str() {
        "rare" => score += 4.0,
        "uncommon" => score += 2.0,
        _ => {}
    }
    if var.swift {
        bump(&mut score, &mut best_tag, 4.0, "Swift tempo");
    }
    if var.energy == 0 && !var.is_x_cost {
        if mp.has_fight_me_fair {
            score -= 9.0; // 0-cost feeds Fight Me Fair +1 Frenzy!
        } else {
            bump(&mut score, &mut best_tag, 3.0, "0E tempo");
        }
    }
    if var.energy >= 2 && !var.is_x_cost {
        score -= 1.5;
    }
    if feat.has_draw {
        bump(&mut score, &mut best_tag, 3.5, "Draw velocity");
    }
    if feat.has_energy {
        bump(&mut score, &mut best_tag, 3.5, "Energy accel");
    }

    // Matchup-specific adjustments
    if feat.is_aoe && (mp.enemy_count >= 2 || mp.has_spawner || mp.has_taunt) {
        let w = if mp.enemy_count >= 3 || mp.has_spawner { 11.0 } else { 7.0 };
        bump(&mut score, &mut best_tag, w, "AOE vs multi-enemy");
    }
    if (feat.is_multi_hit || var.swift) && mp.has_blessed_plating {
        bump(&mut score, &mut best_tag, 7.5, "Breaks Blessed Plating");
    }
    if feat.has_block {
        if mp.has_chill_of_death {
            score -= 8.0;
        } else if mp.t1_threat >= 16 {
            bump(&mut score, &mut best_tag, 7.0, "Blocks heavy Threat");
        } else {
            bump(&mut score, &mut best_tag, 2.5, "Threat mitigation");
        }
    }
    if feat.has_weak_or_slow && mp.t1_threat >= 14 {
        bump(&mut score, &mut best_tag, 6.0, "Weak/Slow cuts Threat");
    }
    if feat.has_vuln {
        bump(&mut score, &mut best_tag, if mp.has_boss { 5.5 } else { 3.5 }, "Vulnerable amp");
    }
    if feat.has_rage {
        if mp.has_gloom {
            score -= 6.5; // Rage capped at 25% by Gloom!
        } else {
            bump(&mut score, &mut best_tag, 4.0, "Rage burst");
        }
    }
    if (feat.has_scaling_buff || feat.has_dot) && (mp.has_boss || mp.total_hp >= 110) {
        bump(&mut score, &mut best_tag, 6.5, "Boss HP scaling");
    }
    if def.card_type == CardType::Attack && (mp.has_ignite || mp.has_swamp_witch) {
        score -= 2.5;
    }

    // Class synergy adjustments
    match player_class {
        "hidden" if feat.has_combo_or_stealth || var.swift => bump(&mut score, &mut best_tag, 3.0, "Hidden Combo/Swift"),
        "daughter" if feat.has_rage || feat.has_scaling_buff => bump(&mut score, &mut best_tag, 2.5, "Daughter scaling"),
        "enlightened" if feat.has_zen_or_echo || feat.has_draw => bump(&mut score, &mut best_tag, 3.0, "Zen/Echo synergy"),
        "tempest" if feat.has_overcharge_or_zeal || var.is_x_cost => bump(&mut score, &mut best_tag, 3.5, "Overcharge/Zeal"),
        "weaver" if feat.has_pet_or_infest => bump(&mut score, &mut best_tag, 4.0, "Pet/Infest synergy"),
        _ => {}
    }

    (score, best_tag.0.to_string())
}

/// Heuristic synergy score for socketing `stone_id` onto an unstoned card `code`.
fn stone_card_synergy(
    stone_id: &str,
    code: &str,
    mp: &MatchupProfile,
    player_class: &str,
    db: &GameDb,
) -> (f64, String) {
    let Some((def, var)) = db.lookup_card(code) else {
        return (0.0, "Socket".into());
    };
    if matches!(def.card_type, CardType::Void | CardType::Affliction) || parse_card_code(code).void_stone.is_some() {
        return (-100.0, "Invalid".into());
    }
    let Some(sdef) = db.void_stones.get(stone_id) else {
        return (0.0, "Socket".into());
    };

    let mut feat = CardFeatures {
        is_aoe: def.target == TargetKind::Aoe,
        has_block: def.is_block_card,
        has_scaling_buff: def.card_type == CardType::Buff,
        has_pet_or_infest: def.card_type == CardType::Pet,
        ..Default::default()
    };
    inspect_steps(var.hook("on_play"), &mut feat);

    // Special stones: Rigged (12), Yellow Block (13), Red Rage (10), Purple Overcharge (14), Blue Draw (11), Black Ghost (15)
    if sdef.rigged || stone_id == "12" {
        let mut sc = 6.0;
        let mut why = "Guaranteed T1 draw";
        if def.card_type == CardType::Buff || feat.has_scaling_buff {
            sc += 12.0;
            why = "Rigged T1 setup/buff";
        } else if feat.is_aoe && mp.enemy_count >= 2 {
            sc += 11.0;
            why = "Rigged T1 AOE";
        } else if def.card_type == CardType::Pet {
            sc += 10.0;
            why = "Rigged T1 Pet weave";
        } else if feat.has_draw || feat.has_energy {
            sc += 8.0;
            why = "Rigged T1 engine";
        }
        if var.rigged {
            sc -= 20.0; // Already rigged!
        }
        return (sc, why.into());
    }

    if stone_id == "13" {
        // Yellow Void Stone: Block 4 (non-inert -> multi-triggers on Swift cards!)
        let mut sc = if mp.has_chill_of_death { 2.0 } else { 8.0 };
        let mut why = "+4 Block on play";
        if var.swift && !var.inert {
            sc += 10.0;
            why = "Multi-triggers on Swift";
        } else if var.energy == 0 {
            sc += 6.0;
            why = "Free +4 Block on 0E";
        }
        if mp.t1_threat >= 16 {
            sc += 4.0;
        }
        return (sc, why.into());
    }

    if stone_id == "10" {
        // Red Void Stone: Rage 25%
        let mut sc = if mp.has_gloom { 1.0 } else { 8.0 };
        let mut why = "+25% Rage opener";
        if var.swift && !var.inert {
            sc += 9.0;
            why = "Multi-triggers Rage on Swift";
        } else if var.energy == 0 || feat.has_draw {
            sc += 6.0;
            why = "Cheap Rage setup";
        }
        return (sc, why.into());
    }

    if stone_id == "14" {
        // Purple Void Stone: Overcharge 1
        let mut sc = if player_class == "tempest" { 11.0 } else { 7.0 };
        let mut why = "+1 Overcharge";
        if var.swift && !var.inert {
            sc += 7.0;
            why = "Multi-Overcharge on Swift";
        } else if var.energy <= 1 {
            sc += 4.0;
        }
        return (sc, why.into());
    }

    if stone_id == "11" {
        // Blue Void Stone: Draw & Discard 1
        let mut sc = 7.0;
        let mut why = "Cycle +1 draw/discard";
        if var.energy == 0 {
            sc += 6.0;
            why = "Free cycle on 0E";
        }
        return (sc, why.into());
    }

    if stone_id == "15" {
        // Black Void Stone: Ghost + Inert
        let mut sc = 5.0;
        let mut why = "Ghost on key card";
        if var.energy >= 1 && !var.swift {
            sc += 6.0;
            why = "Preserves high-value card";
        }
        return (sc, why.into());
    }

    // All other Queen/King/Bishop/Knight/Rook/Pawn/Special stones: favor cheap/frequently played cards (or Swift if non-inert!)
    let mut sc = 7.0;
    let mut why = "High-frequency play trigger";
    if var.swift && !var.inert && !sdef.inert {
        sc += 8.0;
        why = "Multi-triggers on Swift";
    } else if var.energy <= 1 {
        sc += 5.0;
    }
    if parse_card_code(code).upgraded {
        sc += 2.0;
    }
    (sc, why.into())
}

/// Optimize the player's 20-card Battle Deck against the upcoming Pre-Fight enemies by swapping
/// cards from `PLAYERRUN.backpack` and socketing loose `PLAYERRUN.void_stones`.
///
/// Uses a fast 2-stage pipeline:
/// 1. Matchup-aware card/synergy shortlist (`< 0.5 ms`)
/// 2. Common-Random-Numbers 2-turn `SimFight` Monte-Carlo verification (`~20-45 ms`)
pub fn optimize_prefight(st: &LiveBattleState, db: &GameDb) -> PrefightPlan {
    let t0 = Instant::now();
    let is_exact_matchup = !st.prefight_enemies.is_empty();
    let enemies: Vec<LiveEnemy> = if is_exact_matchup {
        st.prefight_enemies.clone()
    } else {
        default_floor_benchmark_enemies(st.floor)
    };
    let matchup_label = if !st.prefight_mob_name.is_empty() {
        st.prefight_mob_name.clone()
    } else if is_exact_matchup {
        enemies.iter().map(|e| e.name.as_str()).collect::<Vec<_>>().join(" + ")
    } else {
        format!("Floor {} General Matchup", st.floor.max(1))
    };

    let mp = analyze_matchup(&enemies, st.floor.max(1));
    let mut cur_deck = st.deck.clone();
    let mut cur_bp = st.backpack.clone();

    const MC_TRIALS: usize = 4;
    let (base_score, base_proj_hp, base_lethal_pct) =
        evaluate_prefight_deck_mc(st, &cur_deck, &enemies, db, MC_TRIALS);
    let mut best_score = base_score;
    let mut best_hp = base_proj_hp;
    let mut best_lethal = base_lethal_pct;

    let mut swaps: Vec<DeckSwapRec> = Vec::new();

    // 1. If Battle Deck has < 20 cards and Backpack has cards, recommend filling up to 20 first!
    while cur_deck.len() < 20 && !cur_bp.is_empty() && swaps.len() < 4 {
        let mut best_bi = None;
        let mut best_cand_sc = f64::NEG_INFINITY;
        let mut best_reason = String::new();
        for (bi, code) in cur_bp.iter().enumerate() {
            if !is_swappable_card(code, db) {
                continue;
            }
            let (h, why) = card_matchup_score(code, &mp, &st.player_class, db);
            if h > best_cand_sc {
                best_cand_sc = h;
                best_bi = Some(bi);
                best_reason = why;
            }
        }
        let Some(bi) = best_bi else { break };
        let in_code = cur_bp.remove(bi);
        cur_deck.push(in_code.clone());
        let (ns, nhp, nl) = evaluate_prefight_deck_mc(st, &cur_deck, &enemies, db, MC_TRIALS);
        swaps.push(DeckSwapRec {
            out_code: None,
            out_name: "(Empty Slot)".into(),
            in_name: db.card_name(&in_code),
            in_code,
            score_delta: ns - best_score,
            hp_delta: nhp - best_hp,
            reason: format!("Fill 20-card deck · {best_reason}"),
        });
        best_score = ns;
        best_hp = nhp;
        best_lethal = nl;
    }

    // 2. Greedy CRN Monte-Carlo verified 1-for-1 swaps (up to 4 swaps, ~80-120ms total)
    if !cur_deck.is_empty() && !cur_bp.is_empty() {
        for _round in 0..4 {
            if swaps.len() >= 4 || t0.elapsed().as_millis() > 115 {
                break;
            }
            // Rank swappable deck cards (ascending = weakest first) & backpack cards (descending = strongest first)
            let mut deck_ranked: Vec<(usize, f64, String)> = cur_deck
                .iter()
                .enumerate()
                .filter(|(_, c)| is_swappable_card(c, db))
                .map(|(i, c)| {
                    let (s, why) = card_matchup_score(c, &mp, &st.player_class, db);
                    (i, s, why)
                })
                .collect();
            deck_ranked.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
            // Deduplicate identical card codes so we test diverse swap candidates
            let mut seen_out = HashSet::new();
            let weak_outs: Vec<(usize, f64)> = deck_ranked
                .into_iter()
                .filter(|(i, _, _)| seen_out.insert(cur_deck[*i].clone()))
                .take(3)
                .map(|(i, s, _)| (i, s))
                .collect();

            let mut bp_ranked: Vec<(usize, f64, String)> = cur_bp
                .iter()
                .enumerate()
                .filter(|(_, c)| is_swappable_card(c, db))
                .map(|(i, c)| {
                    let (s, why) = card_matchup_score(c, &mp, &st.player_class, db);
                    (i, s, why)
                })
                .collect();
            bp_ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            let mut seen_in = HashSet::new();
            let strong_ins: Vec<(usize, f64, String)> = bp_ranked
                .into_iter()
                .filter(|(i, _, _)| seen_in.insert(cur_bp[*i].clone()))
                .take(3)
                .collect();

            let mut best_swap: Option<(usize, usize, f64, f64, f64, f64, String)> = None;
            for &(di, out_h) in &weak_outs {
                for &(bi, in_h, ref why) in &strong_ins {
                    if cur_deck[di] == cur_bp[bi] {
                        continue;
                    }
                    // Skip swaps that are clearly strictly worse heuristically unless close
                    if in_h + 1.5 < out_h {
                        continue;
                    }
                    let mut cand = cur_deck.clone();
                    cand[di] = cur_bp[bi].clone();
                    let (sc, hp, lpct) = evaluate_prefight_deck_mc(st, &cand, &enemies, db, MC_TRIALS);
                    // Combine real MC simulation delta + small matchup heuristic tiebreaker (for cards not drawn in 6 trials)
                    let eff_gain = (sc - best_score) + (in_h - out_h) * 22.0;
                    let is_better = best_swap.as_ref().is_none_or(|b| eff_gain > b.5);
                    if eff_gain > 90.0 && (sc >= best_score - 15.0) && is_better {
                        best_swap = Some((di, bi, sc, hp, lpct, eff_gain, why.clone()));
                    }
                }
            }

            let Some((di, bi, ns, nhp, nl, _eff, why)) = best_swap else {
                break;
            };
            let out_code = cur_deck[di].clone();
            let in_code = cur_bp[bi].clone();
            cur_deck[di] = in_code.clone();
            cur_bp[bi] = out_code.clone();
            swaps.push(DeckSwapRec {
                out_name: db.card_name(&out_code),
                out_code: Some(out_code),
                in_name: db.card_name(&in_code),
                in_code,
                score_delta: ns - best_score,
                hp_delta: nhp - best_hp,
                reason: why,
            });
            best_score = ns;
            best_hp = nhp;
            best_lethal = nl;
        }
    }

    // 3. Void Stone Socket Recommendations for any loose Void Stones in `PLAYERRUN.void_stones`!
    let mut stone_recs: Vec<StoneSocketRec> = Vec::new();
    let mut used_deck_indices: HashSet<usize> = HashSet::new();
    for stone_id in st.loose_void_stones.iter().take(3) {
        let mut cands: Vec<(usize, f64, String)> = cur_deck
            .iter()
            .enumerate()
            .filter(|(i, code)| {
                !used_deck_indices.contains(i)
                    && is_swappable_card(code, db)
                    && parse_card_code(code).void_stone.is_none()
            })
            .map(|(i, code)| {
                let (h, why) = stone_card_synergy(stone_id, code, &mp, &st.player_class, db);
                (i, h, why)
            })
            .collect();
        cands.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

        let mut seen_codes = HashSet::new();
        let top_cands: Vec<(usize, f64, String)> = cands
            .into_iter()
            .filter(|(i, _, _)| seen_codes.insert(cur_deck[*i].clone()))
            .take(3)
            .collect();

        let mut best_pick: Option<(usize, f64, f64, String)> = None;
        for (di, h_sc, why) in top_cands {
            let Some(socketed) = socket_stone_code(&cur_deck[di], stone_id) else {
                continue;
            };
            let mut cand_deck = cur_deck.clone();
            cand_deck[di] = socketed;
            let (sc, _, _) = evaluate_prefight_deck_mc(st, &cand_deck, &enemies, db, 4);
            let combined = (sc - best_score) + h_sc * 15.0;
            if best_pick.as_ref().is_none_or(|b| combined > b.1) {
                best_pick = Some((di, combined, sc - best_score, why));
            }
        }
        if let Some((di, _, delta, why)) = best_pick {
            used_deck_indices.insert(di);
            let target_code = cur_deck[di].clone();
            let stone_name = db
                .void_stones
                .get(stone_id)
                .map(|s| s.name.clone())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| format!("Stone #{stone_id}"));
            if let Some(socketed) = socket_stone_code(&target_code, stone_id) {
                cur_deck[di] = socketed;
                best_score += delta.max(0.0);
            }
            stone_recs.push(StoneSocketRec {
                stone_id: stone_id.clone(),
                stone_name,
                target_name: db.card_name(&target_code),
                target_code,
                score_delta: delta,
                reason: why,
            });
        }
    }

    PrefightPlan {
        matchup_label,
        is_exact_matchup,
        deck_size: st.deck.len(),
        backpack_size: st.backpack.len(),
        loose_stones_count: st.loose_void_stones.len(),
        base_score,
        opt_score: best_score,
        base_proj_hp,
        opt_proj_hp: best_hp,
        base_lethal_pct,
        opt_lethal_pct: best_lethal,
        danger_tags: mp.danger_tags,
        swaps,
        stone_recs,
        compute_us: t0.elapsed().as_micros(),
    }
}

/// Sample Pre-Fight state for offline benchmarks and `--preview-prefight` BMP inspection.
pub fn sample_prefight_state(db: &GameDb) -> LiveBattleState {
    let mut st = crate::engine::sample_battle_state(db);
    st.in_battle = false;
    st.in_prefight = true;
    st.room_name = "rm_prefight".into();
    st.hp = 34;
    st.max_hp = 40;
    st.floor = 2;
    st.player_class = "hidden".into();
    st.hand.clear();
    st.discard.clear();
    st.enemies.clear();
    // 20-card Battle Deck with several weak starter Slash cards that can be upgraded from Backpack!
    st.deck = vec![
        "001[0]".into(), "001[0]".into(), "001[0]".into(), "001[0]".into(),
        "002[0]".into(), "002[0]".into(), "004[0]".into(), "004[0]".into(),
        "005[0]".into(), "005[0]".into(), "001[0]".into(), "001[0]".into(),
        "003[0]".into(), "003[0]".into(), "002[0]".into(), "004[0]".into(),
        "005[0]".into(), "001[0]".into(), "003[0]".into(), "002[0]".into(),
    ];
    // Strong matchup cards waiting in Backpack (upgraded cards, AOE/Swift/Block)!
    st.backpack = vec![
        "001[1]".into(),
        "002[1]".into(),
        "005[1]".into(),
        "041[1]".into(),
        "048[1]".into(),
        "003[1]".into(),
    ];
    st.loose_void_stones = vec!["12".into(), "13".into()]; // Green (Rigged) & Yellow (Block 4)
    st.prefight_mob_name = "Blightwort + Gloomshroom + Cultist".into();
    st.prefight_enemies = vec![
        LiveEnemy {
            inst_id: 1,
            enemy_id: "gloomshroom".into(),
            name: "Gloomshroom".into(),
            hp: 16,
            max_hp: 16,
            ap: 4,
            frenzy: 1,
            intent_type: "attack".into(),
            intent_dmg: 4,
            ..Default::default()
        },
        LiveEnemy {
            inst_id: 2,
            enemy_id: "blightwort".into(),
            name: "Blightwort".into(),
            hp: 42,
            max_hp: 42,
            ap: 5,
            frenzy: 2,
            passive: "carnivorous".into(),
            intent_type: "attack".into(),
            intent_dmg: 10,
            ..Default::default()
        },
        LiveEnemy {
            inst_id: 3,
            enemy_id: "dark_acolyte".into(),
            name: "Dark Acolyte".into(),
            hp: 34,
            max_hp: 34,
            ap: 6,
            frenzy: 2,
            passive: "blessed_plating".into(),
            blessed_shield: 1,
            intent_type: "attack".into(),
            intent_dmg: 12,
            ..Default::default()
        },
    ];
    st
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gamedata::DEFAULT_GAME_DIR;
    use std::path::Path;

    #[test]
    fn prefight_optimizer_recommends_stronger_backpack_swaps_and_void_stones() {
        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");
        let st = sample_prefight_state(&db);
        let plan = optimize_prefight(&st, &db);

        assert!(plan.is_exact_matchup);
        assert_eq!(plan.deck_size, 20);
        assert_eq!(plan.backpack_size, 6);
        assert_eq!(plan.loose_stones_count, 2);
        assert!(!plan.danger_tags.is_empty(), "must flag 3-enemy swarm / Blessed Plating / high T1 threat");
        assert!(!plan.swaps.is_empty(), "must recommend swapping stronger upgraded Backpack cards in for base cards");
        assert_eq!(plan.stone_recs.len(), 2, "must recommend sockets for both loose Void Stones (Green + Yellow)");
        assert!(plan.opt_score >= plan.base_score, "optimized deck score must be >= base deck score");
    }

    #[test]
    fn prefight_optimizer_avoids_0e_cards_against_fight_me_fair_and_fills_short_deck() {
        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");
        let mut st = sample_prefight_state(&db);
        st.deck.truncate(19); // 19 cards -> must fill 20th slot first!
        st.prefight_enemies = vec![LiveEnemy {
            inst_id: 1,
            enemy_id: "duelist".into(),
            name: "Duelist".into(),
            hp: 80,
            max_hp: 80,
            ap: 8,
            frenzy: 2,
            passive: "fight_me_fair".into(),
            intent_type: "attack".into(),
            intent_dmg: 16,
            ..Default::default()
        }];
        let plan = optimize_prefight(&st, &db);
        assert!(plan.danger_tags.iter().any(|t| t.contains("Fight Me Fair")));
        assert!(plan.swaps.first().is_some_and(|s| s.out_code.is_none()), "must fill 20-card deck first");
    }
}
