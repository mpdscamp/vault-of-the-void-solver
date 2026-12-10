//! Complete Clairvoyant Multi-Turn Combat Solver & Full Script VM for Vault of the Void.
//!
//! Handles ALL 5 classes (Hidden, Daughter of the Void, Enlightened, Tempest, Weaver),
//! ALL 596 cards, ALL 163 buffs, ALL 506 artifacts/perks/instabilities/challenge-coin items,
//! ALL 51 spells, ALL 14 potions, ALL 28 void stones, ALL 46 zeals, ALL 70 enemy passives
//! and 290 enemy abilities, Weaver Pets & Infest, X-Cost cards, exact WELL512a reshuffles,
//! smart Discard/Sift/Recur/Pet selection, and Clairvoyant multi-turn lookahead.

use crate::gamedata::{
    AoeCheck, ArithOp, CardFilter, CardType, CondClause, CondVal, GameDb, ScriptOp, ScriptStep,
    TargetKind, ValExpr, parse_card_code,
};
use crate::mem::{LiveBattleState, LiveCard, LiveEnemy, LivePotion, LiveSpell};
use crate::rng::Well512;
use serde::Serialize;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

const MAX_HOOK_DEPTH: u8 = 10;
const MAX_PET_SLOTS: usize = 5;

#[derive(Debug, Clone, Serialize)]
pub enum StepKind {
    PlayCard { hand_idx: usize, card_name: String, target_enemy: Option<usize> },
    PurgeCard { hand_idx: usize, card_name: String },
    PetAction { pet_slot: usize, pet_name: String, action_key: String, target_enemy: Option<usize> },
    CastSpell { spell_idx: usize, spell_name: String, target_enemy: Option<usize> },
    UsePotion { potion_idx: usize, potion_name: String, target_enemy: Option<usize> },
    EndTurn,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlannedStep {
    pub step_num: usize,
    pub label: String,
    pub detail: String,
    pub kind: StepKind,
    pub src_xy: Option<[f32; 2]>,
    pub dst_xy: Option<[f32; 2]>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpcomingDraw {
    pub pos: usize,
    pub card_name: String,
    pub after_shuffle: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct FightPlan {
    pub compute_us: u128,
    pub nodes_evaluated: usize,
    pub is_lethal_this_turn: bool,
    pub is_lethal_next_turn: bool,
    pub projected_hp: i32,
    pub projected_threat_taken: i32,
    pub projected_kills: usize,
    pub projected_dmg_dealt: i32,
    pub steps: Vec<PlannedStep>,
    pub next_turn_preview: Vec<String>,
    pub upcoming_draws: Vec<UpcomingDraw>,
}

#[derive(Debug, Clone)]
struct SimCard {
    code: String,
    id: String,
    upgraded: bool,
    void_stone: Option<String>,
    energy_override: Option<i32>,
    stored_value: i32,
    pet_ap_buff: i32,
    foreseen: bool,
    volatile_card: bool,
    expel_override: bool,
    unplayable: bool,
    inert_active: bool,
    rebounded_this_turn: bool,
    stone_used_this_turn: bool,
    orig_hand_idx: Option<usize>,
    orig_xy: Option<[f32; 2]>,
}

impl SimCard {
    fn from_code(code: String, db: &GameDb) -> Self {
        let p = parse_card_code(&code);
        let (vol, exp, unpl, inert) = db
            .lookup_card(&code)
            .map(|(_, v)| (v.volatile_card, v.expel, v.unplayable, v.inert))
            .unwrap_or((false, false, false, false));
        Self {
            code,
            id: p.id,
            upgraded: p.upgraded,
            void_stone: p.void_stone,
            energy_override: None,
            stored_value: 0,
            pet_ap_buff: 0,
            foreseen: false,
            volatile_card: vol || p.is_void_generated || p.is_ghost,
            expel_override: exp,
            unplayable: unpl,
            inert_active: inert,
            rebounded_this_turn: false,
            stone_used_this_turn: false,
            orig_hand_idx: None,
            orig_xy: None,
        }
    }
}

#[derive(Debug, Clone)]
struct SimInfest {
    key: String,
    countdown: i32,
    value: i32,
    counter: i32,
    trigger_count: i32,
    trigger: Vec<ScriptStep>,
    effects: HashMap<String, Vec<ScriptStep>>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
struct SimEnemy {
    enemy_id: String,
    name: String,
    hp: i32,
    max_hp: i32,
    block: i32,
    ap: i32,
    frenzy: i32,
    weak: i32,
    vulnerable: i32,
    slow: i32,
    bleed: i32,
    shii: i32,
    shock: i32,
    future_strike: i32,
    fatigue: i32,
    congeal: i32,
    amplify: i32,
    tranquilize: i32,
    evasive: i32,
    taunt: i32,
    immune: bool,
    minion: bool,
    blessed_shield: i32,
    p_shift: i32,
    blood_retrieval_triggered: bool,
    passive: String,
    passive_val: i32,
    passive_counter: i32,
    ability_queued: String,
    intent_type: String,
    intent_dmg: i32,
    quick_anger_ready: bool,
    shackled_ready: bool,
    without_number_debuffed: bool,
    dmg_taken_this_turn: i32,
    attacks_taken_this_turn: i32,
    infests: Vec<SimInfest>,
    enemy_vals: Vec<(String, i32)>,
    orig_idx: usize,
    orig_xy: [f32; 2],
}

#[derive(Debug, Clone)]
struct SimSpell {
    id: String,
    name: String,
    cooldown: i32,
    value: i32,
    ready: bool,
    orig_idx: usize,
    orig_xy: [f32; 2],
}

#[derive(Debug, Clone)]
struct SimPotion {
    id: String,
    name: String,
    ready: bool,
    orig_idx: usize,
    orig_xy: [f32; 2],
}

#[derive(Debug, Clone)]
struct SimBuff {
    id: String,
    counter: i32,
    ready: bool,
    extra: String,
    extra_vals: Vec<(String, i32)>,
    extra_lists: Vec<(String, Vec<String>)>,
}

#[derive(Debug, Clone)]
struct SimArtifact {
    id: String,
    counter: i32,
    ready: bool,
    extra: String,
    extra_vals: Vec<(String, i32)>,
    extra_lists: Vec<(String, Vec<String>)>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
struct SimPet {
    slot: usize,
    card_code: String,
    card_id: String,
    name: String,
    ap: i32,
    base_ap: i32,
    actions_left: i32,
    max_actions: i32,
    orig_xy: [f32; 2],
}

#[derive(Debug, Clone)]
struct SimZeal {
    id: String,
    threshold: i32,
    triggered: bool,
}

#[derive(Debug, Clone)]
struct TempEffect {
    hooks: HashMap<String, Vec<ScriptStep>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum OwnerKind {
    None,
    Buff(String),
    Artifact(String),
    Pet(usize),
    Infest(usize, usize),
}

#[derive(Debug, Clone, Default)]
struct ExecCtx {
    target_enemy: Option<usize>,
    effect_target_enemy: Option<usize>,
    is_attack: bool,
    is_card_play: bool,
    is_spell_cast: bool,
    card_code: Option<String>,
    card_number_clean: String,
    card_energy: i32,
    card_base_energy: i32,
    card_is_x_cost: bool,
    x_cost: i32,
    card_type: Option<CardType>,
    card_swift: bool,
    card_heavy: bool,
    card_block: bool,
    card_volatile: bool,
    card_expel: bool,
    card_spider: bool,
    card_upgraded: bool,
    card_foreseen: bool,
    card_balanced: bool,
    card_can_rebound: bool,
    card_has_void_stone: bool,
    card_void_stone: Option<String>,
    card_rarity: String,
    card_target: TargetKind,
    amount: i32,
    overflow: i32,
    stored_value: i32,
    local_counter: i32,
    pet_slot: Option<usize>,
    effect_pet_slot: Option<usize>,
    pet_ap: i32,
    pet_base_ap: i32,
    pet_action_attack: bool,
    pet_action_target: bool,
    duplicate_code: Option<String>,
    replaced_code: Option<String>,
    locked: bool,
    from_delay_rage: bool,
    from_delay_block: bool,
    from_bleed_trigger: bool,
    from_soultithe: bool,
    from_echo_wall: bool,
    from_zeal_increase: bool,
    from_future_strike: bool,
    shock_triggered: bool,
    zeal_triggering: bool,
    discard_from_hand: bool,
    enemy_suicide: bool,
    extra_triggers: i32,
    cancel_spell: bool,
    override_dest: Option<String>, // "hand", "top_deck", "bottom_deck", "expel", "rebound"
    depth: u8,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
struct SimFight {
    player_class: String,
    floor: i32,
    is_elite: bool,
    round: i32,
    run_seed: i64,
    room_seedbump: i64,
    has_battle_seed: bool,
    hp: i32,
    max_hp: i32,
    energy: i32,
    max_energy: i32,
    threat: i32,
    delay_block: i32,
    delay_delay_block: i32,
    rage: i32,
    delay_rage: i32,
    combo: i32,
    combo_max: i32,
    overcharge: i32,
    soultithe: i32,
    corruption: i32,
    corruption_locked: bool,
    death_strike: i32,
    echo_wall: i32,
    zen: bool,
    zen_cards_left: i32,
    chain_type: String,
    chain_count: i32,
    zeal: i32,
    void_coins: i32,
    stealth: i32,
    // Player debuffs & statuses
    fatigue: i32,
    fumble: i32,
    cripple: i32,
    poison: i32,
    burning: i32,
    vulnerable_player: i32,
    hex: i32,
    stun: i32,
    confuse: i32,
    fear: i32,
    haunted: i32,
    set_up: i32,
    // Draw & counters
    draw_per_turn: i32,
    bonus_draw: i32,
    delay_draw: i32,
    hand_limit: usize,
    counter_val: i32,
    cards_played_total: i32,
    cards_this_round: i32,
    abilities_played: i32,
    attacks_played: i32,
    buffs_played: i32,
    pets_played: i32,
    purges_this_round: i32,
    discards_this_round: i32,
    draws_this_round: i32,
    pets_woven_this_round: i32,
    pets_unravelled_this_round: i32,
    buff_expelled_this_turn: bool,
    potions_used: i32,
    dmg_dealt_total: i32,
    cards_destroyed: i32,
    // In-battle Instability / Challenge Coin modifiers & combat telemetry
    instab_one_for_all: i32,
    instab_eroding_sanity: i32,
    instab_adaption: i32,
    instab_what_comes_around: i32,
    what_comes_around_done: bool,
    death_save_used: bool,
    essence_gained: i32,
    // Collections
    hand: Vec<SimCard>,
    deck: Vec<String>,
    foreseen_deck: Vec<bool>,
    discard: Vec<String>,
    expel: Vec<String>,
    enemies: Vec<SimEnemy>,
    spells: Vec<SimSpell>,
    potions: Vec<SimPotion>,
    buffs: Vec<SimBuff>,
    artifacts: Vec<SimArtifact>,
    pets: Vec<SimPet>,
    zeals: Vec<SimZeal>,
    temp_effects: Vec<TempEffect>,
    rng: Well512,
}

impl SimFight {
    fn from_live(st: &LiveBattleState, db: &GameDb) -> Self {
        let hand = st
            .hand
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let (var_unpl, var_inert) = db
                    .lookup_card(&c.code)
                    .map(|(_, v)| (v.unplayable, v.inert))
                    .unwrap_or((false, false));
                SimCard {
                    code: c.code.clone(),
                    id: c.id.clone(),
                    upgraded: c.upgraded,
                    void_stone: c.void_stone.clone(),
                    energy_override: c.energy_override,
                    stored_value: c.stored_value,
                    pet_ap_buff: c.pet_ap_buff,
                    foreseen: c.foreseen,
                    volatile_card: c.volatile_card,
                    expel_override: c.expel,
                    unplayable: c.unplayable || var_unpl,
                    inert_active: c.inert_active || var_inert,
                    rebounded_this_turn: c.rebounded,
                    stone_used_this_turn: false,
                    orig_hand_idx: Some(i),
                    orig_xy: Some([c.x, c.y]),
                }
            })
            .collect();

        let enemies = st
            .enemies
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let pval = if e.passive_val > 0 {
                    e.passive_val
                } else {
                    db.enemy_abilities
                        .get(&e.passive)
                        .map(|d| d.value_for_tier(st.floor.saturating_sub(1) as usize))
                        .unwrap_or(0)
                };
                let infests = e
                    .infests
                    .iter()
                    .map(|inf| SimInfest {
                        key: inf.key.clone(),
                        countdown: inf.countdown,
                        value: inf.value,
                        counter: inf.counter,
                        trigger_count: 1,
                        trigger: Vec::new(),
                        effects: HashMap::new(),
                    })
                    .collect();
                let blessed = if e.blessed_shield > 0 {
                    e.blessed_shield
                } else if e.passive == "blessed_plating" {
                    1
                } else {
                    0
                };
                SimEnemy {
                    enemy_id: e.enemy_id.clone(),
                    name: e.name.clone(),
                    hp: e.hp,
                    max_hp: e.max_hp.max(1),
                    block: e.block,
                    ap: e.ap,
                    frenzy: e.frenzy.max(1),
                    weak: e.weak,
                    vulnerable: if e.passive == "endless_suffering" { e.vulnerable.max(99) } else { e.vulnerable },
                    slow: e.slow,
                    bleed: e.bleed,
                    shii: e.shii,
                    shock: e.shock,
                    future_strike: e.future_strike,
                    fatigue: e.fatigue,
                    congeal: e.congeal,
                    amplify: e.amplify,
                    tranquilize: e.tranquilize,
                    evasive: e.evasive,
                    taunt: e.taunt,
                    immune: e.immune,
                    minion: e.minion,
                    blessed_shield: blessed,
                    p_shift: e.p_shift,
                    blood_retrieval_triggered: e.blood_retrieval_triggered,
                    passive: e.passive.clone(),
                    passive_val: pval,
                    passive_counter: e.passive_counter,
                    ability_queued: e.ability_queued.clone(),
                    intent_type: e.intent_type.clone(),
                    intent_dmg: e.intent_dmg,
                    quick_anger_ready: e.passive == "quick_to_anger",
                    shackled_ready: e.shackled_ready || e.passive == "shackled",
                    without_number_debuffed: false,
                    dmg_taken_this_turn: 0,
                    attacks_taken_this_turn: 0,
                    infests,
                    enemy_vals: Vec::new(),
                    orig_idx: i,
                    orig_xy: [e.x, e.y],
                }
            })
            .collect();

        let spells = st
            .spells
            .iter()
            .enumerate()
            .map(|(i, s)| SimSpell {
                id: s.id.clone(),
                name: s.name.clone(),
                cooldown: s.cooldown,
                value: s.value,
                ready: s.ready,
                orig_idx: i,
                orig_xy: [s.x, s.y],
            })
            .collect();

        let potions = st
            .potions
            .iter()
            .enumerate()
            .map(|(i, p)| SimPotion {
                id: p.id.clone(),
                name: p.name.clone(),
                ready: p.ready,
                orig_idx: i,
                orig_xy: [p.x, p.y],
            })
            .collect();

        let buffs = st
            .buffs
            .iter()
            .map(|b| SimBuff {
                id: b.id.clone(),
                counter: b.counter,
                ready: b.ready,
                extra: b.extra.clone(),
                extra_vals: b.extra_vals.clone(),
                extra_lists: Vec::new(),
            })
            .collect();

        let artifacts = st
            .artifacts
            .iter()
            .map(|a| SimArtifact {
                id: a.id.clone(),
                counter: a.counter,
                ready: a.ready,
                extra: a.extra.clone(),
                extra_vals: a.extra_vals.clone(),
                extra_lists: Vec::new(),
            })
            .collect();

        let pets = st
            .pets
            .iter()
            .map(|p| SimPet {
                slot: p.slot,
                card_code: p.card_code.clone(),
                card_id: p.card_id.clone(),
                name: p.name.clone(),
                ap: p.ap,
                base_ap: p.base_ap,
                actions_left: p.actions_left,
                max_actions: p.max_actions.max(1),
                orig_xy: [p.x, p.y],
            })
            .collect();

        let zeals = st
            .zeals
            .iter()
            .map(|z| SimZeal {
                id: z.id.clone(),
                threshold: z.threshold,
                triggered: z.triggered,
            })
            .collect();

        let deck_len = st.deck.len();

        Self {
            player_class: st.player_class.clone(),
            floor: st.floor.max(1),
            is_elite: st.is_elite,
            round: st.battle_round.max(1),
            run_seed: st.run_seed,
            room_seedbump: st.room_seedbump,
            has_battle_seed: st.has_battle_seed,
            hp: st.hp,
            max_hp: st.max_hp.max(1),
            energy: st.energy,
            max_energy: st.max_energy.max(1),
            // Live RAM `threat` is already net remaining Threat (never double-subtract `block`!).
            threat: st.threat.max(0),
            delay_block: st.delay_block,
            delay_delay_block: st.delay_delay_block,
            rage: st.rage,
            delay_rage: st.delay_rage,
            combo: st.combo,
            combo_max: st.combo_max.max(1),
            overcharge: st.overcharge,
            soultithe: st.soultithe,
            corruption: st.corruption,
            corruption_locked: false,
            death_strike: st.death_strike,
            echo_wall: st.echo_wall,
            zen: st.zen,
            zen_cards_left: if st.zen { 5 } else { 0 },
            chain_type: st.chain_type.clone(),
            chain_count: st.chain_count,
            zeal: st.zeal,
            void_coins: st.void_coins,
            stealth: st.stealth,
            fatigue: st.fatigue,
            fumble: st.fumble,
            cripple: st.cripple,
            poison: st.poison,
            burning: st.burning,
            vulnerable_player: st.vulnerable_player,
            hex: st.hex,
            stun: st.stun,
            confuse: st.confuse,
            fear: st.fear,
            haunted: st.haunted,
            set_up: st.set_up,
            draw_per_turn: st.draw_per_turn.clamp(1, 10),
            bonus_draw: st.bonus_draw,
            delay_draw: st.delay_draw,
            hand_limit: st.hand_limit.clamp(5, 12) as usize,
            counter_val: 0,
            cards_played_total: st.cards_this_round,
            cards_this_round: st.cards_this_round,
            abilities_played: st.cards_ability_this_round,
            attacks_played: st.cards_attack_this_round,
            buffs_played: st.cards_buff_this_round,
            pets_played: st.cards_pet_this_round,
            purges_this_round: st.cards_purged_this_round,
            discards_this_round: st.cards_discarded_this_round,
            draws_this_round: 0,
            pets_woven_this_round: st.pets_woven_this_round,
            pets_unravelled_this_round: st.pets_unravelled_this_round,
            buff_expelled_this_turn: false,
            potions_used: 0,
            dmg_dealt_total: 0,
            cards_destroyed: 0,
            instab_one_for_all: st.instab_one_for_all,
            instab_eroding_sanity: st.instab_eroding_sanity,
            instab_adaption: st.instab_adaption,
            instab_what_comes_around: st.instab_what_comes_around,
            what_comes_around_done: st.what_comes_around_done,
            death_save_used: false,
            essence_gained: 0,
            hand,
            deck: st.deck.clone(),
            foreseen_deck: vec![false; deck_len],
            discard: st.discard.clone(),
            expel: st.expel.clone(),
            enemies,
            spells,
            potions,
            buffs,
            artifacts,
            pets,
            zeals,
            temp_effects: Vec::new(),
            rng: Well512::from_live(st.well_state, st.well_index),
        }
    }

    #[inline]
    fn all_enemies_dead(&self) -> bool {
        let has_non_minion = self.enemies.iter().any(|e| !e.minion);
        if has_non_minion {
            self.enemies.iter().filter(|e| !e.minion).all(|e| e.hp <= 0)
        } else {
            self.enemies.iter().all(|e| e.hp <= 0)
        }
    }

    #[inline]
    fn alive_enemies_count(&self) -> usize {
        self.enemies.iter().filter(|e| e.hp > 0).count()
    }

    #[inline]
    fn has_enemy_passive(&self, passive: &str) -> bool {
        self.enemies.iter().any(|e| e.hp > 0 && e.passive == passive)
    }

    fn enemy_passive_val(&self, passive: &str) -> i32 {
        self.enemies
            .iter()
            .find(|e| e.hp > 0 && e.passive == passive)
            .map(|e| e.passive_val)
            .unwrap_or(0)
    }

    fn has_buff(&self, id: &str) -> bool {
        self.buffs.iter().any(|b| b.id == id)
    }

    fn has_artifact(&self, id: &str) -> bool {
        self.artifacts.iter().any(|a| a.id == id)
    }

    fn is_enemy_immune(&self, idx: usize) -> bool {
        let Some(e) = self.enemies.get(idx) else { return true };
        if e.hp <= 0 { return true; }
        if e.immune { return true; }
        if e.passive == "grim_glow" && self.hand.len() as i32 >= e.passive_val.max(4) {
            return true;
        }
        if e.passive == "planar_shift" {
            let limit = if e.p_shift > 0 { e.p_shift } else { e.passive_val.max(2) };
            if e.attacks_taken_this_turn >= limit {
                return true;
            }
        }
        if e.passive == "on_the_move"
            && self.enemies.iter().enumerate().any(|(j, o)| j != idx && o.hp > 0 && o.name.to_lowercase().contains("steed"))
        {
            return true;
        }
        false
    }

    fn legal_attack_targets(&self) -> Vec<usize> {
        let taunt_targets: Vec<usize> = self
            .enemies
            .iter()
            .enumerate()
            .filter(|(i, e)| e.hp > 0 && e.taunt > 0 && !self.is_enemy_immune(*i))
            .map(|(i, _)| i)
            .collect();
        if !taunt_targets.is_empty() {
            return taunt_targets;
        }
        let all_valid: Vec<usize> = self
            .enemies
            .iter()
            .enumerate()
            .filter(|(i, e)| e.hp > 0 && !self.is_enemy_immune(*i))
            .map(|(i, _)| i)
            .collect();
        // Evasive enemies cannot be targeted by attacks while any non-evasive target exists!
        let non_evasive: Vec<usize> = all_valid
            .iter()
            .copied()
            .filter(|&i| self.enemies[i].evasive <= 0)
            .collect();
        if !non_evasive.is_empty() {
            non_evasive
        } else {
            all_valid
        }
    }

    fn compute_max_energy(&self, db: &GameDb) -> i32 {
        // Buff "022" (Overcharge) already defines `script_max_energy: [{add: "overcharge"}]`.
        // Avoid double-counting when live RAM includes buff "022".
        let mut val = self.max_energy + if self.has_buff("022") { 0 } else { self.overcharge };
        let ctx = ExecCtx::default();
        val = self.apply_value_modifier_hook("script_max_energy", val, &ctx, db);
        val.max(1)
    }

    fn compute_combo_max(&self, db: &GameDb) -> i32 {
        let mut val = self.combo_max;
        let ctx = ExecCtx::default();
        val = self.apply_value_modifier_hook("script_combo_max", val, &ctx, db);
        val.max(1)
    }

    fn compute_energy_gain_per_turn(&self, db: &GameDb) -> i32 {
        // Vault of the Void base energy gain is 2/turn (energy carries over up to max_energy).
        // Overcharge adds +1 energy/turn (already via buff "022" `script_energy_gain` if present).
        let mut val = 2 + if self.overcharge > 0 && !self.has_buff("022") { 1 } else { 0 };
        let ctx = ExecCtx::default();
        val = self.apply_value_modifier_hook("script_energy_gain", val, &ctx, db);
        (val - self.stun).max(0)
    }

    fn apply_value_modifier_hook(&self, hook: &str, initial: i32, ctx: &ExecCtx, db: &GameDb) -> i32 {
        let mut val = initial as f64;
        // Run priority modifiers first, then non-priority modifiers (matching VoV priority flag).
        for want_prio in [true, false] {
            for b in &self.buffs {
                if let Some(def) = db.buffs.get(&b.id) {
                    if let Some(steps) = def.hooks.get(hook) {
                        val = self.eval_modifier_steps(steps, val, ctx, &OwnerKind::Buff(b.id.clone()), want_prio, db);
                    }
                }
            }
            for a in &self.artifacts {
                if let Some(def) = db.items.get(&a.id) {
                    if let Some(steps) = def.hooks.get(hook) {
                        val = self.eval_modifier_steps(steps, val, ctx, &OwnerKind::Artifact(a.id.clone()), want_prio, db);
                    }
                }
            }
        }
        ((val - 1e-9).ceil()) as i32
    }

    fn eval_modifier_steps(
        &self,
        steps: &[ScriptStep],
        mut val: f64,
        ctx: &ExecCtx,
        owner: &OwnerKind,
        want_priority: bool,
        db: &GameDb,
    ) -> f64 {
        let mut local_ctr = self.owner_counter(owner, ctx);
        for step in steps {
            if !self.check_conditions(&step.conditions, ctx, owner, db) {
                continue;
            }
            for op in &step.ops {
                match op {
                    ScriptOp::CounterSet(ve) if !want_priority => {
                        local_ctr = self.eval_val(ve, ctx, owner, db);
                    }
                    ScriptOp::ModAdd { val: ve, priority } if *priority == want_priority => {
                        let v = match ve {
                            ValExpr::Var(s) if s.trim_start_matches('^') == "counter" => local_ctr as f64,
                            _ => self.eval_val_f64(ve, ctx, owner, db),
                        };
                        val += v;
                    }
                    ScriptOp::ModSub { val: ve, priority } if *priority == want_priority => {
                        let v = match ve {
                            ValExpr::Var(s) if s.trim_start_matches('^') == "counter" => local_ctr as f64,
                            _ => self.eval_val_f64(ve, ctx, owner, db),
                        };
                        val -= v;
                    }
                    ScriptOp::ModMul { val: ve, priority } if *priority == want_priority => {
                        val = (val * self.eval_val_f64(ve, ctx, owner, db) - 1e-9).ceil();
                    }
                    ScriptOp::ModDiv { val: ve, priority } if *priority == want_priority => {
                        let d = self.eval_val_f64(ve, ctx, owner, db);
                        if d.abs() > 1e-9 {
                            val = (val / d - 1e-9).ceil();
                        }
                    }
                    ScriptOp::ModSet { val: ve, priority } if *priority == want_priority => {
                        val = self.eval_val_f64(ve, ctx, owner, db);
                    }
                    ScriptOp::ModAtLeast(ve) if !want_priority => {
                        val = val.max(self.eval_val_f64(ve, ctx, owner, db));
                    }
                    ScriptOp::ModFloor if !want_priority => {
                        val = (val + 1e-9).floor();
                    }
                    _ => {}
                }
            }
        }
        val
    }

    fn card_energy(&self, c: &SimCard, db: &GameDb) -> i32 {
        if let Some((def, var)) = db.lookup_card(&c.code) {
            if var.is_x_cost {
                return self.energy.max(0);
            }
            // Foresight reduces a card's cost to 0 until played!
            let base = if c.foreseen {
                0
            } else {
                c.energy_override.unwrap_or(var.energy)
            };
            let ctx = ExecCtx {
                card_code: Some(c.code.clone()),
                card_number_clean: c.id.clone(),
                card_energy: base,
                card_base_energy: var.energy,
                card_is_x_cost: var.is_x_cost,
                card_type: Some(def.card_type),
                card_swift: var.swift,
                card_heavy: var.heavy,
                card_block: def.is_block_card,
                card_volatile: c.volatile_card,
                card_expel: c.expel_override || var.expel,
                card_spider: def.is_spider,
                card_upgraded: c.upgraded,
                card_foreseen: c.foreseen,
                card_balanced: var.balanced,
                card_has_void_stone: c.void_stone.is_some(),
                card_void_stone: c.void_stone.clone(),
                card_rarity: def.rarity.clone(),
                ..Default::default()
            };
            let mut cost = base;
            // Avoid double-counting Confusion (buff "026") and Zen (buff "072") when present in `self.buffs`
            if self.confuse > 0 && !self.has_buff("026") {
                cost += self.confuse;
            }
            if self.zen && !self.has_buff("072") && !self.has_artifact("1039") {
                cost -= 1;
            }
            cost = self.apply_value_modifier_hook("script_card_energy", cost, &ctx, db);
            return cost.max(0);
        }
        if c.foreseen { 0 } else { c.energy_override.unwrap_or(1).max(0) }
    }

    fn card_purgeable(&self, c: &SimCard, db: &GameDb) -> bool {
        if c.volatile_card {
            return false;
        }
        db.lookup_card(&c.code)
            .map(|(def, v)| v.purgeable && !matches!(def.card_type, CardType::Affliction | CardType::Void))
            .unwrap_or(true)
    }

    fn card_has_purge_effect(&self, c: &SimCard, db: &GameDb) -> bool {
        let base_has = db
            .lookup_card(&c.code)
            .map(|(_, v)| !v.hook("on_purge").is_empty())
            .unwrap_or(false);
        let stone_has = c
            .void_stone
            .as_ref()
            .and_then(|sid| db.void_stones.get(sid))
            .map(|st| !st.hook("on_purge").is_empty())
            .unwrap_or(false);
        base_has || stone_has
    }

    fn state_hash(&self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.hp.hash(&mut h);
        self.energy.hash(&mut h);
        self.max_energy.hash(&mut h);
        self.threat.hash(&mut h);
        self.delay_block.hash(&mut h);
        self.delay_delay_block.hash(&mut h);
        self.rage.hash(&mut h);
        self.delay_rage.hash(&mut h);
        self.combo.hash(&mut h);
        self.overcharge.hash(&mut h);
        self.soultithe.hash(&mut h);
        self.corruption.hash(&mut h);
        self.corruption_locked.hash(&mut h);
        self.death_strike.hash(&mut h);
        self.echo_wall.hash(&mut h);
        self.zen.hash(&mut h);
        self.zen_cards_left.hash(&mut h);
        self.chain_type.hash(&mut h);
        self.chain_count.hash(&mut h);
        self.zeal.hash(&mut h);
        self.void_coins.hash(&mut h);
        self.stealth.hash(&mut h);
        self.fatigue.hash(&mut h);
        self.fumble.hash(&mut h);
        self.cripple.hash(&mut h);
        self.poison.hash(&mut h);
        self.burning.hash(&mut h);
        self.vulnerable_player.hash(&mut h);
        self.hex.hash(&mut h);
        self.stun.hash(&mut h);
        self.confuse.hash(&mut h);
        self.fear.hash(&mut h);
        self.haunted.hash(&mut h);
        self.set_up.hash(&mut h);
        self.bonus_draw.hash(&mut h);
        self.delay_draw.hash(&mut h);
        self.cards_this_round.hash(&mut h);
        self.abilities_played.hash(&mut h);
        self.attacks_played.hash(&mut h);
        self.buffs_played.hash(&mut h);
        self.pets_played.hash(&mut h);
        self.purges_this_round.hash(&mut h);
        self.discards_this_round.hash(&mut h);
        self.draws_this_round.hash(&mut h);
        self.pets_woven_this_round.hash(&mut h);
        self.pets_unravelled_this_round.hash(&mut h);
        self.potions_used.hash(&mut h);
        self.cards_destroyed.hash(&mut h);
        self.what_comes_around_done.hash(&mut h);
        self.death_save_used.hash(&mut h);
        self.deck.hash(&mut h);
        self.foreseen_deck.hash(&mut h);
        self.discard.hash(&mut h);
        self.expel.len().hash(&mut h);
        for c in &self.hand {
            c.code.hash(&mut h);
            c.foreseen.hash(&mut h);
            c.energy_override.hash(&mut h);
            c.stored_value.hash(&mut h);
            c.pet_ap_buff.hash(&mut h);
            c.volatile_card.hash(&mut h);
            c.expel_override.hash(&mut h);
            c.unplayable.hash(&mut h);
            c.rebounded_this_turn.hash(&mut h);
            c.stone_used_this_turn.hash(&mut h);
        }
        for e in &self.enemies {
            e.hp.hash(&mut h);
            e.block.hash(&mut h);
            e.ap.hash(&mut h);
            e.frenzy.hash(&mut h);
            e.weak.hash(&mut h);
            e.vulnerable.hash(&mut h);
            e.slow.hash(&mut h);
            e.bleed.hash(&mut h);
            e.shii.hash(&mut h);
            e.shock.hash(&mut h);
            e.future_strike.hash(&mut h);
            e.fatigue.hash(&mut h);
            e.congeal.hash(&mut h);
            e.amplify.hash(&mut h);
            e.tranquilize.hash(&mut h);
            e.evasive.hash(&mut h);
            e.taunt.hash(&mut h);
            e.immune.hash(&mut h);
            e.blessed_shield.hash(&mut h);
            e.passive_counter.hash(&mut h);
            e.attacks_taken_this_turn.hash(&mut h);
            e.infests.len().hash(&mut h);
            for inf in &e.infests {
                inf.key.hash(&mut h);
                inf.countdown.hash(&mut h);
                inf.counter.hash(&mut h);
                inf.trigger_count.hash(&mut h);
            }
        }
        for b in &self.buffs {
            b.id.hash(&mut h);
            b.counter.hash(&mut h);
            b.ready.hash(&mut h);
            b.extra.hash(&mut h);
            b.extra_vals.hash(&mut h);
        }
        for a in &self.artifacts {
            a.id.hash(&mut h);
            a.counter.hash(&mut h);
            a.ready.hash(&mut h);
            a.extra.hash(&mut h);
            a.extra_vals.hash(&mut h);
        }
        for p in &self.pets {
            p.slot.hash(&mut h);
            p.card_code.hash(&mut h);
            p.ap.hash(&mut h);
            p.actions_left.hash(&mut h);
        }
        for s in &self.spells {
            s.ready.hash(&mut h);
            s.cooldown.hash(&mut h);
            s.value.hash(&mut h);
        }
        for p in &self.potions {
            p.ready.hash(&mut h);
        }
        for z in &self.zeals {
            z.triggered.hash(&mut h);
        }
        self.temp_effects.len().hash(&mut h);
        self.rng.hash(&mut h);
        h.finish()
    }

    fn owner_counter(&self, owner: &OwnerKind, ctx: &ExecCtx) -> i32 {
        match owner {
            OwnerKind::Buff(id) => self.buffs.iter().find(|b| b.id == *id).map(|b| b.counter).unwrap_or(0),
            OwnerKind::Artifact(id) => self.artifacts.iter().find(|a| a.id == *id).map(|a| a.counter).unwrap_or(0),
            OwnerKind::Pet(slot) => self.pets.iter().find(|p| p.slot == *slot).map(|p| p.ap).unwrap_or(0),
            OwnerKind::Infest(ei, ii) => self.enemies.get(*ei).and_then(|e| e.infests.get(*ii)).map(|x| x.counter).unwrap_or(0),
            OwnerKind::None => ctx.local_counter,
        }
    }

    fn set_owner_counter(&mut self, owner: &OwnerKind, ctx: &mut ExecCtx, val: i32) {
        match owner {
            OwnerKind::Buff(id) => {
                if let Some(b) = self.buffs.iter_mut().find(|b| b.id == *id) { b.counter = val; }
            }
            OwnerKind::Artifact(id) => {
                if let Some(a) = self.artifacts.iter_mut().find(|a| a.id == *id) { a.counter = val; }
            }
            OwnerKind::Infest(ei, ii) => {
                if let Some(inf) = self.enemies.get_mut(*ei).and_then(|e| e.infests.get_mut(*ii)) {
                    inf.counter = val;
                }
            }
            OwnerKind::Pet(_) | OwnerKind::None => {
                ctx.local_counter = val;
                self.counter_val = val;
            }
        }
    }

    fn owner_ready(&self, owner: &OwnerKind) -> bool {
        match owner {
            OwnerKind::Buff(id) => self.buffs.iter().find(|b| b.id == *id).map(|b| b.ready).unwrap_or(true),
            OwnerKind::Artifact(id) => self.artifacts.iter().find(|a| a.id == *id).map(|a| a.ready).unwrap_or(true),
            _ => true,
        }
    }

    fn set_owner_ready(&mut self, owner: &OwnerKind, val: bool) {
        match owner {
            OwnerKind::Buff(id) => {
                if let Some(b) = self.buffs.iter_mut().find(|b| b.id == *id) { b.ready = val; }
            }
            OwnerKind::Artifact(id) => {
                if let Some(a) = self.artifacts.iter_mut().find(|a| a.id == *id) { a.ready = val; }
            }
            _ => {}
        }
    }

    fn owner_extra(&self, owner: &OwnerKind) -> &str {
        match owner {
            OwnerKind::Buff(id) => self.buffs.iter().find(|b| b.id == *id).map(|b| b.extra.as_str()).unwrap_or(""),
            OwnerKind::Artifact(id) => self.artifacts.iter().find(|a| a.id == *id).map(|a| a.extra.as_str()).unwrap_or(""),
            _ => "",
        }
    }

    fn owner_extra_val(&self, owner: &OwnerKind, key: &str) -> i32 {
        match owner {
            OwnerKind::Buff(id) => self.buffs.iter().find(|b| b.id == *id)
                .and_then(|b| b.extra_vals.iter().find(|(k, _)| k == key).map(|(_, v)| *v))
                .unwrap_or(0),
            OwnerKind::Artifact(id) => self.artifacts.iter().find(|a| a.id == *id)
                .and_then(|a| a.extra_vals.iter().find(|(k, _)| k == key).map(|(_, v)| *v))
                .unwrap_or(0),
            _ => 0,
        }
    }

    fn set_owner_extra_val(&mut self, owner: &OwnerKind, key: &str, val: i32) {
        let upsert = |vec: &mut Vec<(String, i32)>| {
            if let Some(p) = vec.iter_mut().find(|(k, _)| k == key) {
                p.1 = val;
            } else {
                vec.push((key.to_string(), val));
            }
        };
        match owner {
            OwnerKind::Buff(id) => {
                if let Some(b) = self.buffs.iter_mut().find(|b| b.id == *id) { upsert(&mut b.extra_vals); }
            }
            OwnerKind::Artifact(id) => {
                if let Some(a) = self.artifacts.iter_mut().find(|a| a.id == *id) { upsert(&mut a.extra_vals); }
            }
            _ => {}
        }
    }

    fn owner_extra_list_contains(&self, owner: &OwnerKind, key: &str, needle: &str) -> bool {
        match owner {
            OwnerKind::Buff(id) => self.buffs.iter().find(|b| b.id == *id)
                .and_then(|b| b.extra_lists.iter().find(|(k, _)| k == key))
                .map(|(_, l)| l.iter().any(|x| x == needle))
                .unwrap_or(false),
            OwnerKind::Artifact(id) => self.artifacts.iter().find(|a| a.id == *id)
                .and_then(|a| a.extra_lists.iter().find(|(k, _)| k == key))
                .map(|(_, l)| l.iter().any(|x| x == needle))
                .unwrap_or(false),
            _ => false,
        }
    }

    fn set_owner_extra_list_empty(&mut self, owner: &OwnerKind, key: &str) {
        let clear = |vec: &mut Vec<(String, Vec<String>)>| {
            if let Some(p) = vec.iter_mut().find(|(k, _)| k == key) {
                p.1.clear();
            } else {
                vec.push((key.to_string(), Vec::new()));
            }
        };
        match owner {
            OwnerKind::Buff(id) => {
                if let Some(b) = self.buffs.iter_mut().find(|b| b.id == *id) { clear(&mut b.extra_lists); }
            }
            OwnerKind::Artifact(id) => {
                if let Some(a) = self.artifacts.iter_mut().find(|a| a.id == *id) { clear(&mut a.extra_lists); }
            }
            _ => {}
        }
    }

    fn push_owner_extra_list(&mut self, owner: &OwnerKind, key: &str, item: String) {
        let push = |vec: &mut Vec<(String, Vec<String>)>| {
            if let Some(p) = vec.iter_mut().find(|(k, _)| k == key) {
                p.1.push(item);
            } else {
                vec.push((key.to_string(), vec![item]));
            }
        };
        match owner {
            OwnerKind::Buff(id) => {
                if let Some(b) = self.buffs.iter_mut().find(|b| b.id == *id) { push(&mut b.extra_lists); }
            }
            OwnerKind::Artifact(id) => {
                if let Some(a) = self.artifacts.iter_mut().find(|a| a.id == *id) { push(&mut a.extra_lists); }
            }
            _ => {}
        }
    }

    fn set_owner_extra(&mut self, owner: &OwnerKind, val: String) {
        match owner {
            OwnerKind::Buff(id) => {
                if let Some(b) = self.buffs.iter_mut().find(|b| b.id == *id) { b.extra = val; }
            }
            OwnerKind::Artifact(id) => {
                if let Some(a) = self.artifacts.iter_mut().find(|a| a.id == *id) { a.extra = val; }
            }
            _ => {}
        }
    }

    fn eval_arith_ops_f64(&self, mut v: f64, ops: &[(ArithOp, ValExpr)], ctx: &ExecCtx, owner: &OwnerKind, db: &GameDb) -> f64 {
        let mut i = 0;
        while i < ops.len() {
            let (op, ref arg_expr) = ops[i];
            let arg = self.eval_val_f64(arg_expr, ctx, owner, db);
            match op {
                ArithOp::Add => v += arg,
                ArithOp::Sub => v -= arg,
                ArithOp::Mul => {
                    v *= arg;
                    if matches!(ops.get(i + 1), Some((ArithOp::Floor, _))) {
                        v = (v + 1e-9).floor();
                        i += 1;
                    } else {
                        v = (v - 1e-9).ceil();
                    }
                }
                ArithOp::Div => {
                    if arg.abs() > 1e-9 {
                        v /= arg;
                        if matches!(ops.get(i + 1), Some((ArithOp::Floor, _))) {
                            v = (v + 1e-9).floor();
                            i += 1;
                        } else {
                            v = (v - 1e-9).ceil();
                        }
                    }
                }
                ArithOp::Floor => {
                    v = (v + 1e-9).floor();
                }
                ArithOp::AtMost => v = v.min(arg),
                ArithOp::AtLeast => v = v.max(arg),
                ArithOp::Modulo => {
                    if arg.abs() > 1e-9 {
                        v %= arg;
                    }
                }
            }
            i += 1;
        }
        v
    }

    /// Evaluate ANY dynamic `ValExpr` in `f64` precision matching GameMaker YYC arithmetic!
    fn eval_val_f64(&self, expr: &ValExpr, ctx: &ExecCtx, owner: &OwnerKind, db: &GameDb) -> f64 {
        match expr {
            ValExpr::Const(v) => *v,
            ValExpr::Var(raw_name) => {
                let name = raw_name.trim_start_matches('^');
                (match name {
                    "counter" => self.owner_counter(owner, ctx),
                    "x_cost" => ctx.x_cost,
                    "amount" => ctx.amount,
                    "overflow" => ctx.overflow,
                    "card_energy" => ctx.card_energy,
                    "card_base_energy" => ctx.card_base_energy,
                    "stored_value" => ctx.stored_value,
                    "pet_ap" | "pet_ap_passive" => ctx.pet_ap,
                    "pet_base_ap" => ctx.pet_base_ap,
                    "combo" => self.combo,
                    "combo_max" => self.compute_combo_max(db),
                    "threat" => self.threat,
                    "rage" => self.rage,
                    "delay_block" => self.delay_block,
                    "delay_delay_block" => self.delay_delay_block,
                    "energy" | "player_energy" => self.energy,
                    "player_energy_max" => self.compute_max_energy(db),
                    "player_energy_missing" => (self.compute_max_energy(db) - self.energy).max(0),
                    "overcharge" => self.overcharge,
                    "soultithe" => self.soultithe,
                    "corruption" => self.corruption,
                    "echo_wall" => self.echo_wall,
                    "zeal" => self.zeal,
                    "zeal_ability_untriggered_count" => self.zeals.iter().filter(|z| !z.triggered).count() as i32,
                    "battle_round" => self.round,
                    "current_floor" => self.floor,
                    "player_health_30%" => ((self.max_hp as f64) * 0.30).ceil() as i32,
                    "cards_hand" | "hand_count" => self.hand.len() as i32,
                    "cards_discard" => self.discard.len() as i32,
                    "cards_expel" => self.expel.len() as i32,
                    "cards_destroy" => self.cards_destroyed,
                    "cards_played" => self.cards_this_round,
                    "cards_ability_this_round" => self.abilities_played,
                    "cards_attack_this_round" => self.attacks_played,
                    "pets_woven_this_round" => self.pets_woven_this_round,
                    "zen_card_count" => self.zen_cards_left,
                    "pet_count" => self.pets.len() as i32,
                    "pet_empty_slots" => (MAX_PET_SLOTS as i32 - self.pets.len() as i32).max(0),
                    "pet_ap_on_board_highest" => self.pets.iter().map(|p| p.ap).max().unwrap_or(0),
                    "pet_spider_count" => self.pets.iter().filter(|p| db.lookup_card(&p.card_code).map(|(c, _)| c.is_spider).unwrap_or(false)).count() as i32,
                    "pet_count_deck" => self.deck.iter().filter(|c| db.lookup_card(c).map(|(d, _)| d.card_type == CardType::Pet).unwrap_or(false)).count() as i32,
                    "affliction_count_hand" => self.hand.iter().filter(|c| db.lookup_card(&c.code).map(|(d, _)| d.card_type == CardType::Affliction || d.card_type == CardType::Void).unwrap_or(false)).count() as i32,
                    "affliction_count_discard" => self.discard.iter().filter(|c| db.lookup_card(c).map(|(d, _)| d.card_type == CardType::Affliction || d.card_type == CardType::Void).unwrap_or(false)).count() as i32,
                    "affliction_count_deck" => self.deck.iter().filter(|c| db.lookup_card(c).map(|(d, _)| d.card_type == CardType::Affliction || d.card_type == CardType::Void).unwrap_or(false)).count() as i32,
                    "affliction_count_all" | "bane_count_all" => {
                        let is_aff = |code: &str| db.lookup_card(code).map(|(d, _)| d.card_type == CardType::Affliction || d.card_type == CardType::Void).unwrap_or(false);
                        (self.hand.iter().filter(|c| is_aff(&c.code)).count()
                            + self.deck.iter().filter(|c| is_aff(c)).count()
                            + self.discard.iter().filter(|c| is_aff(c)).count()) as i32
                    }
                    "attack_count_hand" => self.hand.iter().filter(|c| db.lookup_card(&c.code).map(|(d, _)| d.card_type == CardType::Attack).unwrap_or(false)).count() as i32,
                    "ability_count_hand" => self.hand.iter().filter(|c| db.lookup_card(&c.code).map(|(d, _)| d.card_type == CardType::Ability).unwrap_or(false)).count() as i32,
                    "foreseen_count_hand" => self.hand.iter().filter(|c| c.foreseen).count() as i32,
                    "foreseen_count_deck" => self.foreseen_deck.iter().filter(|&&f| f).count() as i32,
                    "foreseen_count_discard" => 0,
                    "deck_numbers_unique_count" => {
                        let mut uniq = std::collections::HashSet::new();
                        for c in &self.deck { uniq.insert(parse_card_code(c).id); }
                        uniq.len() as i32
                    }
                    "spell_cooldown" => self.spells.first().map(|s| s.cooldown).unwrap_or(0),
                    "spell_value" => self.spells.first().map(|s| s.value).unwrap_or(0),
                    "player_debuff_count" => {
                        let mut n = 0;
                        if self.fatigue > 0 { n += 1; }
                        if self.fumble > 0 { n += 1; }
                        if self.cripple > 0 { n += 1; }
                        if self.poison > 0 { n += 1; }
                        if self.burning > 0 { n += 1; }
                        if self.vulnerable_player > 0 { n += 1; }
                        if self.hex > 0 { n += 1; }
                        if self.stun > 0 { n += 1; }
                        if self.confuse > 0 { n += 1; }
                        if self.fear > 0 { n += 1; }
                        if self.haunted > 0 { n += 1; }
                        n
                    }
                    // Target enemy variables
                    "bleed" | "target_bleed" => ctx.target_enemy.and_then(|i| self.enemies.get(i)).map(|e| e.bleed).unwrap_or(0),
                    "shock" => ctx.target_enemy.and_then(|i| self.enemies.get(i)).map(|e| e.shock).unwrap_or(0),
                    "shii" => ctx.target_enemy.and_then(|i| self.enemies.get(i)).map(|e| e.shii).unwrap_or(0),
                    "weak" => ctx.target_enemy.and_then(|i| self.enemies.get(i)).map(|e| e.weak).unwrap_or(0),
                    "vulnerable" => ctx.target_enemy.and_then(|i| self.enemies.get(i)).map(|e| e.vulnerable).unwrap_or(0),
                    "slow" => ctx.target_enemy.and_then(|i| self.enemies.get(i)).map(|e| e.slow).unwrap_or(0),
                    "fatigue" => ctx.target_enemy.and_then(|i| self.enemies.get(i)).map(|e| e.fatigue).unwrap_or(self.fatigue),
                    "future_strike" => ctx.target_enemy.and_then(|i| self.enemies.get(i)).map(|e| e.future_strike).unwrap_or(0),
                    "evasive" => ctx.target_enemy.and_then(|i| self.enemies.get(i)).map(|e| e.evasive).unwrap_or(0),
                    "enemy_frenzy" => ctx.target_enemy.and_then(|i| self.enemies.get(i)).map(|e| e.frenzy).unwrap_or(1),
                    // Board-wide enemy aggregates
                    "bleed_all" => self.enemies.iter().filter(|e| e.hp > 0).map(|e| e.bleed).sum(),
                    "shock_all" => self.enemies.iter().filter(|e| e.hp > 0).map(|e| e.shock).sum(),
                    "fatigue_all" => self.enemies.iter().filter(|e| e.hp > 0).map(|e| e.fatigue).sum(),
                    "enemies_bleeding" => self.enemies.iter().filter(|e| e.hp > 0 && e.bleed > 0).count() as i32,
                    "enemies_fatigued" => self.enemies.iter().filter(|e| e.hp > 0 && e.fatigue > 0).count() as i32,
                    "enemies_slow" => self.enemies.iter().filter(|e| e.hp > 0 && e.slow > 0).count() as i32,
                    "enemies_weak" => self.enemies.iter().filter(|e| e.hp > 0 && e.weak > 0).count() as i32,
                    "enemies_attacking" => self.enemies.iter().filter(|e| e.hp > 0 && e.intent_type == "attack").count() as i32,
                    "enemies_infest" => self.enemies.iter().filter(|e| e.hp > 0 && !e.infests.is_empty()).count() as i32,
                    "infest_count" => ctx.target_enemy.and_then(|i| self.enemies.get(i)).map(|e| e.infests.len() as i32).unwrap_or(0),
                    "infest_highest" => ctx.target_enemy.and_then(|i| self.enemies.get(i)).and_then(|e| e.infests.iter().map(|x| x.countdown).max()).unwrap_or(0),
                    "infest_lowest" => ctx.target_enemy.and_then(|i| self.enemies.get(i)).and_then(|e| e.infests.iter().map(|x| x.countdown).min()).unwrap_or(0),
                    other => {
                        // Check owner extra_vals first, then enemy custom values
                        let ev = self.owner_extra_val(owner, other);
                        if ev != 0 {
                            ev
                        } else {
                            ctx.target_enemy
                                .and_then(|i| self.enemies.get(i))
                                .and_then(|e| e.enemy_vals.iter().find(|(k, _)| k == other).map(|(_, v)| *v))
                                .unwrap_or(0)
                        }
                    }
                }) as f64
            }
            ValExpr::Arith { base, ops } => {
                let v = self.eval_val_f64(base, ctx, owner, db);
                self.eval_arith_ops_f64(v, ops, ctx, owner, db)
            }
        }
    }

    /// Evaluate ANY dynamic `ValExpr` to integer (defaulting to `ceil()`, matching VoV YYC).
    fn eval_val(&self, expr: &ValExpr, ctx: &ExecCtx, owner: &OwnerKind, db: &GameDb) -> i32 {
        let v = self.eval_val_f64(expr, ctx, owner, db);
        ((v - 1e-9).ceil()) as i32
    }

    fn clot_discount(&self, db: &GameDb) -> i32 {
        let ctx = ExecCtx::default();
        let after = self.apply_value_modifier_hook("on_clot", 0, &ctx, db);
        (-after).max(0)
    }

    fn matches_void_stone(stone_id: Option<&str>, want: &str, db: &GameDb) -> bool {
        let Some(sid) = stone_id else { return false };
        if sid == want {
            return true;
        }
        db.void_stones
            .get(sid)
            .map(|st| st.stone_type.eq_ignore_ascii_case(want))
            .unwrap_or(false)
    }

    fn resolve_target_override(&self, spec: &str, ctx: &ExecCtx) -> Option<usize> {
        match spec.trim_start_matches('^') {
            "enemy_highest_hp" => self
                .enemies
                .iter()
                .enumerate()
                .filter(|(i, e)| e.hp > 0 && !self.is_enemy_immune(*i))
                .max_by_key(|(_, e)| e.hp)
                .map(|(i, _)| i),
            "enemy_highest_hp_bypass_immune" => self
                .enemies
                .iter()
                .enumerate()
                .filter(|(_, e)| e.hp > 0)
                .max_by_key(|(_, e)| e.hp)
                .map(|(i, _)| i),
            "enemy_effect_target" => ctx.effect_target_enemy.or(ctx.target_enemy),
            _ => ctx.target_enemy,
        }
    }

    fn aoe_enemy_indices(&self, aoe_check: Option<&AoeCheck>, target_enemy: Option<usize>) -> Vec<usize> {
        let mut out = Vec::new();
        for i in 0..self.enemies.len() {
            let e = &self.enemies[i];
            if e.hp <= 0 {
                continue;
            }
            if let Some(ac) = aoe_check {
                if let Some(need_bleed) = ac.bleed_aoe {
                    if (e.bleed > 0) != need_bleed {
                        continue;
                    }
                }
                if let Some(min_fat) = ac.fatigue_more_aoe {
                    if e.fatigue < min_fat {
                        continue;
                    }
                }
                if ac.neighbours {
                    if let Some(ti) = target_enemy {
                        let diff = if i > ti { i - ti } else { ti - i };
                        if diff != 1 {
                            continue;
                        }
                    } else {
                        continue;
                    }
                }
            }
            out.push(i);
        }
        out
    }

    /// Evaluate ALL 120+ condition keys in Vault of the Void!
    /// NOTE: In VoV JSON, ALL `*_less: X` mean `<= X` and ALL `*_more: X` mean `>= X`!
    fn check_conditions(&self, clauses: &[CondClause], ctx: &ExecCtx, owner: &OwnerKind, db: &GameDb) -> bool {
        for c in clauses {
            if !self.check_one_condition(c, ctx, owner, db) {
                return false;
            }
        }
        true
    }

    fn check_one_condition(&self, c: &CondClause, ctx: &ExecCtx, owner: &OwnerKind, db: &GameDb) -> bool {
        let want_int = |def: i32| match &c.val {
            CondVal::Int(x) => *x,
            CondVal::Float(f) => f.round() as i32,
            CondVal::Bool(b) => if *b { 1 } else { 0 },
            CondVal::Str(s) => s.parse::<i32>().unwrap_or(def),
            CondVal::IntList(list) => list.first().copied().unwrap_or(def),
            _ => def,
        };
        let want_bool = || match &c.val {
            CondVal::Bool(b) => *b,
            CondVal::Int(x) => *x != 0,
            CondVal::Float(f) => f.abs() > 1e-9,
            _ => true,
        };
        let tgt = ctx.target_enemy.and_then(|i| self.enemies.get(i));

        match c.key.as_str() {
            "counter" => self.owner_counter(owner, ctx) == want_int(0),
            "counter_more" => self.owner_counter(owner, ctx) >= want_int(1),
            "counter_less" => self.owner_counter(owner, ctx) <= want_int(0),
            "counter_even" => (self.owner_counter(owner, ctx) % 2 == 0) == want_bool(),
            "counter_odd" => (self.owner_counter(owner, ctx) % 2 != 0) == want_bool(),
            "ready" | "ready_once" => self.owner_ready(owner) == want_bool(),
            "opener" => (self.cards_this_round <= 1) == want_bool(),
            "follow_up" => {
                let is_fu = self.zen
                    || (!self.chain_type.is_empty()
                        && ctx.card_type.map(|t| t.as_str() == self.chain_type).unwrap_or(false));
                is_fu == want_bool()
            }
            "solo" => (self.alive_enemies_count() == 1) == want_bool(),
            "mob_group" => match &c.val {
                CondVal::Bool(b) => (self.alive_enemies_count() >= 2) == *b,
                CondVal::Int(_) => false,
                _ => (self.alive_enemies_count() >= 2) == want_bool(),
            },
            "turn" => self.round == want_int(1),
            "turn_even" => (self.round % 2 == 0) == want_bool(),
            "turn_odd" => (self.round % 2 != 0) == want_bool(),
            "turn_every_third" => (self.round % 3 == 0) == want_bool(),
            "discharge" => self.overcharge >= want_int(1),
            // Official rule: Threshold checks Soultithe >= X (NOT Corruption)!
            "threshold" => self.soultithe >= want_int(1),
            "clot" => {
                let need = (want_int(1) - self.clot_discount(db)).max(1);
                tgt.map(|e| e.bleed >= need).unwrap_or(false)
            }
            "perfect" => (self.threat == 0) == want_bool(),
            "zen" => self.zen == want_bool(),
            "zen_condition" => (self.zen || self.chain_count >= 2) == want_bool(),
            "chain_type" => match &c.val {
                CondVal::Str(s) => self.chain_type == *s,
                CondVal::StrList(list) => list.iter().any(|s| s == &self.chain_type),
                _ => true,
            },
            "chain_count" => self.chain_count >= want_int(1),
            "zeal_more" => self.zeal >= want_int(1),
            "zeal_triggering" => ctx.zeal_triggering == want_bool(),
            "overcharge_more" => self.overcharge >= want_int(1),
            "overcharge_less" => self.overcharge <= want_int(0),
            "threat_more" => self.threat >= want_int(1),
            "threat_less" => self.threat <= want_int(0),
            "rage_more" => self.rage >= want_int(1),
            "rage_less" => self.rage <= want_int(0),
            "combo_more" => self.combo >= want_int(1),
            "combo_less" => self.combo <= want_int(0),
            "soultithe_more" => self.soultithe >= want_int(1),
            "soultithe_less" => self.soultithe <= want_int(0),
            "soultithe_even" => (self.soultithe % 2 == 0) == want_bool(),
            "soultithe_odd" => (self.soultithe % 2 != 0) == want_bool(),
            "corruption_more" => self.corruption >= want_int(1),
            "corruption_less" => self.corruption <= want_int(0),
            "death_strike_more" => self.death_strike >= want_int(1),
            "player_energy_more" => self.energy >= want_int(1),
            "player_energy_less" => self.energy <= want_int(0),
            "player_health_more" => self.hp >= want_int(1),
            "player_health_less" => self.hp <= want_int(self.max_hp),
            "player_debuff_any" => {
                let any_debuff = self.fatigue
                    + self.fumble
                    + self.cripple
                    + self.poison
                    + self.burning
                    + self.vulnerable_player
                    + self.hex
                    + self.stun
                    + self.confuse
                    + self.fear
                    + self.haunted
                    > 0;
                any_debuff == want_bool()
            }
            "hexed" => (self.hex > 0) == want_bool(),
            "elite_fight" => self.is_elite == want_bool(),
            // Card context conditions
            "card_type" => {
                let ct = ctx.card_type.map(|t| t.as_str()).unwrap_or("");
                match &c.val {
                    CondVal::Str(s) => ct == s,
                    CondVal::StrList(list) => list.iter().any(|s| s == ct),
                    _ => true,
                }
            }
            "card_swift" => ctx.card_swift == want_bool(),
            "card_heavy" => ctx.card_heavy == want_bool(),
            "card_block" => ctx.card_block == want_bool(),
            "card_volatile" => ctx.card_volatile == want_bool(),
            "card_expel" => ctx.card_expel == want_bool(),
            "card_spider" => ctx.card_spider == want_bool(),
            "card_upgraded" => ctx.card_upgraded == want_bool(),
            "card_foreseen" => ctx.card_foreseen == want_bool(),
            "card_balanced" => ctx.card_balanced == want_bool(),
            "card_can_rebound" => ctx.card_can_rebound == want_bool(),
            "card_void_stone" => match &c.val {
                CondVal::Bool(b) => ctx.card_has_void_stone == *b,
                CondVal::Str(s) => Self::matches_void_stone(ctx.card_void_stone.as_deref(), s, db),
                CondVal::StrList(list) => list.iter().any(|s| Self::matches_void_stone(ctx.card_void_stone.as_deref(), s, db)),
                _ => ctx.card_has_void_stone,
            },
            "card_void_stone_any" => match &c.val {
                CondVal::Bool(b) => ctx.card_has_void_stone == *b,
                CondVal::Str(s) => Self::matches_void_stone(ctx.card_void_stone.as_deref(), s, db),
                CondVal::StrList(list) => list.iter().any(|s| Self::matches_void_stone(ctx.card_void_stone.as_deref(), s, db)),
                _ => ctx.card_has_void_stone,
            },
            "card_can_socket" => ctx.card_has_void_stone != want_bool(),
            "card_energy_more" => ctx.card_energy >= want_int(1),
            "card_energy_less" => ctx.card_energy <= want_int(0),
            "card_base_energy_more" => ctx.card_base_energy >= want_int(1),
            "card_energy_modified" => (ctx.card_energy != ctx.card_base_energy) == want_bool(),
            "x_cost" => ctx.card_is_x_cost == want_bool(),
            "card_rarity" => match &c.val {
                CondVal::Str(s) => ctx.card_rarity == *s,
                CondVal::StrList(l) => l.iter().any(|s| s == &ctx.card_rarity),
                _ => true,
            },
            "card_target" => match &c.val {
                CondVal::Str(s) => (s == "single" && ctx.card_target == TargetKind::Single) || (s == "aoe" && ctx.card_target == TargetKind::Aoe),
                _ => true,
            },
            "card_number_any" => {
                let cid = ctx.card_code.as_deref().map(|s| parse_card_code(s).id).unwrap_or_default();
                match &c.val {
                    CondVal::Str(s) => cid == parse_card_code(s).id,
                    CondVal::StrList(l) => l.iter().any(|s| cid == parse_card_code(s).id),
                    _ => true,
                }
            }
            "hand_contains" => match &c.val {
                CondVal::Str(s) => {
                    let target_id = parse_card_code(s).id;
                    self.hand.iter().any(|hc| hc.id == target_id || db.lookup_card(&hc.code).map(|(d, _)| d.card_type.as_str() == s.as_str()).unwrap_or(false))
                }
                _ => !self.hand.is_empty(),
            },
            "rigged" => ctx.card_code.as_deref().and_then(|cc| db.lookup_card(cc)).map(|(_, v)| v.rigged).unwrap_or(false) == want_bool(),
            // Enemy conditions
            "target_attacking" => tgt.map(|e| e.intent_type == "attack").unwrap_or(false) == want_bool(),
            "weak" => tgt.map(|e| e.weak > 0).unwrap_or(false) == want_bool(),
            "vulnerable" => tgt.map(|e| e.vulnerable > 0).unwrap_or(false) == want_bool(),
            "slow" => tgt.map(|e| e.slow > 0).unwrap_or(false) == want_bool(),
            "bleed_more" => tgt.map(|e| e.bleed >= want_int(1)).unwrap_or(false),
            "shock_more" => tgt.map(|e| e.shock >= want_int(1)).unwrap_or(false),
            "fatigue_more" => tgt.map(|e| e.fatigue >= want_int(1)).unwrap_or(false),
            "fatigue_less" => tgt.map(|e| e.fatigue <= want_int(0)).unwrap_or(false),
            "future_strike_less" => tgt.map(|e| e.future_strike <= want_int(0)).unwrap_or(false),
            "enemy_has_debuff" | "debuff_any" => tgt.map(|e| e.weak + e.vulnerable + e.slow + e.bleed + e.shock + e.fatigue > 0).unwrap_or(false) == want_bool(),
            "enemy_hp_percent_less" => tgt
                .map(|e| match &c.val {
                    CondVal::Float(f) => (e.hp as f64) <= (e.max_hp.max(1) as f64) * (*f) + 1e-9,
                    CondVal::Int(p) => e.hp * 100 <= e.max_hp.max(1) * (*p),
                    _ => false,
                })
                .unwrap_or(false),
            "enemy_hp_percent_more" => tgt
                .map(|e| match &c.val {
                    CondVal::Float(f) => (e.hp as f64) >= (e.max_hp.max(1) as f64) * (*f) - 1e-9,
                    CondVal::Int(p) => e.hp * 100 >= e.max_hp.max(1) * (*p),
                    _ => false,
                })
                .unwrap_or(false),
            "enemy_shii_over" => tgt
                .map(|e| match &c.val {
                    CondVal::Float(f) => (e.shii as f64) > (e.hp as f64) * (*f),
                    CondVal::Bool(b) => (e.shii > e.hp) == *b,
                    CondVal::Int(n) => (e.shii as f64) > (e.hp as f64) * (*n as f64),
                    _ => e.shii > e.hp,
                })
                .unwrap_or(false),
            "enemy_value_get" => match &c.val {
                CondVal::MixedList(items) if items.len() >= 2 => {
                    let key = match &items[0] { CondVal::Str(s) => s.as_str(), _ => "" };
                    let expected = match &items[1] {
                        CondVal::Bool(b) => if *b { 1 } else { 0 },
                        CondVal::Int(x) => *x,
                        _ => 0,
                    };
                    tgt.map(|e| {
                        let cur = e.enemy_vals.iter().find(|(k, _)| k == key).map(|(_, v)| *v).unwrap_or(0);
                        cur == expected
                    })
                    .unwrap_or(false)
                }
                _ => true,
            },
            "enemy_suicide" => ctx.enemy_suicide == want_bool(),
            "infest_check_all" => match &c.val {
                CondVal::KeyVal(key, inner) => {
                    let want_exists = match inner.as_ref() {
                        CondVal::Bool(b) => *b,
                        CondVal::Int(x) => *x != 0,
                        _ => true,
                    };
                    let mut alive = self.enemies.iter().filter(|e| e.hp > 0).peekable();
                    if alive.peek().is_none() {
                        false
                    } else if want_exists {
                        alive.all(|e| e.infests.iter().any(|inf| inf.key == *key))
                    } else {
                        !alive.any(|e| e.infests.iter().any(|inf| inf.key == *key))
                    }
                }
                _ => self.enemies.iter().filter(|e| e.hp > 0).all(|e| !e.infests.is_empty()) == want_bool(),
            },
            // Pet conditions
            "pet_count_more" => (self.pets.len() as i32) >= want_int(1),
            "pet_count_less" => (self.pets.len() as i32) <= want_int(MAX_PET_SLOTS as i32),
            "pet_empty_count_more" => ((MAX_PET_SLOTS as i32) - (self.pets.len() as i32)) >= want_int(1),
            "pets_full" => (self.pets.len() >= MAX_PET_SLOTS) == want_bool(),
            "pets_empty" => self.pets.is_empty() == want_bool(),
            "pet_ap_more" => ctx.pet_ap >= want_int(1),
            "pet_ap_spend" => ctx.pet_ap >= want_int(1),
            "pet_spiders_more" => (self.pets.iter().filter(|p| db.lookup_card(&p.card_code).map(|(d, _)| d.is_spider).unwrap_or(false)).count() as i32) >= want_int(1),
            "pet_has_attack" => ctx.pet_slot.and_then(|s| self.pets.iter().find(|p| p.slot == s)).and_then(|p| db.lookup_card(&p.card_code)).map(|(_, v)| v.pet_actions.iter().any(|a| a.is_attack)).unwrap_or(false) == want_bool(),
            "pet_has_action" => ctx.pet_slot.and_then(|s| self.pets.iter().find(|p| p.slot == s)).map(|p| p.actions_left > 0).unwrap_or(false) == want_bool(),
            "pet_action_attack" => ctx.pet_action_attack == want_bool(),
            "pet_action_target" => ctx.pet_action_target == want_bool(),
            "pet_slot" => ctx.pet_slot == Some(want_int(0) as usize),
            // Spell / Buff / Item / Extra / Event source checks
            "item_check" => match &c.val {
                CondVal::Str(id) => self.has_artifact(id),
                CondVal::KeyVal(id, inner) => {
                    let want_exists = match inner.as_ref() {
                        CondVal::Bool(b) => *b,
                        CondVal::Int(x) => *x != 0,
                        _ => true,
                    };
                    self.has_artifact(id) == want_exists
                }
                _ => false,
            },
            "buff_check" => match &c.val {
                CondVal::Str(id) => self.has_buff(id),
                CondVal::KeyVal(id, inner) => {
                    let want_exists = match inner.as_ref() {
                        CondVal::Bool(b) => *b,
                        CondVal::Int(x) => *x != 0,
                        _ => true,
                    };
                    self.has_buff(id) == want_exists
                }
                _ => false,
            },
            "spell_ready" => self.spells.iter().any(|s| s.ready) == want_bool(),
            "spell_casting" => ctx.is_spell_cast == want_bool(),
            "spell_value" => self.spells.first().map(|s| s.value == want_int(0)).unwrap_or(false),
            "spell_value_more" => self.spells.first().map(|s| s.value >= want_int(1)).unwrap_or(false),
            "spell_value_less" => self.spells.first().map(|s| s.value <= want_int(0)).unwrap_or(false),
            "from_card_play" => ctx.is_card_play == want_bool(),
            "from_delay_rage" => ctx.from_delay_rage == want_bool(),
            "from_delay_block" => ctx.from_delay_block == want_bool(),
            "from_bleed_trigger" => ctx.from_bleed_trigger == want_bool(),
            "from_soultithe" => ctx.from_soultithe == want_bool(),
            "from_echo_wall" => ctx.from_echo_wall == want_bool(),
            "from_zeal_increase" => ctx.from_zeal_increase == want_bool(),
            "from_future_strike" => ctx.from_future_strike == want_bool(),
            "shock_triggered" => ctx.shock_triggered == want_bool(),
            "discard_from_hand" => ctx.discard_from_hand == want_bool(),
            "extra_equals" => match &c.val {
                CondVal::Str(s) => self.owner_extra(owner) == s,
                CondVal::KeyVal(k, inner) => {
                    let expected = match inner.as_ref() {
                        CondVal::Int(x) => *x,
                        CondVal::Bool(b) => if *b { 1 } else { 0 },
                        CondVal::Str(s) => s.parse::<i32>().unwrap_or(0),
                        _ => 0,
                    };
                    self.owner_extra_val(owner, k) == expected
                }
                _ => false,
            },
            "extra_contains" => match &c.val {
                CondVal::Str(s) => self.owner_extra(owner).contains(s.as_str()),
                CondVal::KeyVal(k, inner) => {
                    let needle = match inner.as_ref() {
                        CondVal::Str(s) if s == "card_number_clean" => ctx.card_number_clean.clone(),
                        CondVal::Str(s) => s.clone(),
                        CondVal::Int(x) => x.to_string(),
                        _ => String::new(),
                    };
                    !needle.is_empty() && self.owner_extra_list_contains(owner, k, &needle)
                }
                _ => false,
            },
            "extra_more" => match &c.val {
                CondVal::KeyVal(k, inner) => {
                    let min_v = match inner.as_ref() {
                        CondVal::Int(x) => *x,
                        CondVal::Float(f) => f.round() as i32,
                        _ => 1,
                    };
                    self.owner_extra_val(owner, k) >= min_v
                }
                _ => self.owner_extra(owner).parse::<i32>().unwrap_or(0) >= want_int(1),
            },
            "with_fatigue" | "card_corruption_damage" | "expel_random_affliction_hand" => true,
            _ => true,
        }
    }

    /// Fire a lifecycle hook across temporary effects, active buffs, active artifacts, board pets, and enemy infests!
    fn fire_hook(&mut self, hook_name: &str, ctx: &mut ExecCtx, db: &GameDb) {
        if ctx.depth >= MAX_HOOK_DEPTH {
            return;
        }
        ctx.depth += 1;

        // 1. Temporary effects (`effects_add`)
        if !self.temp_effects.is_empty() {
            let temp_steps: Vec<Vec<ScriptStep>> = self
                .temp_effects
                .iter()
                .filter_map(|te| te.hooks.get(hook_name).cloned())
                .collect();
            for steps in temp_steps {
                self.exec_steps(&steps, ctx, &OwnerKind::None, db);
            }
        }

        // 2. Active player buffs (`buffs.json`)
        let buff_ids: Vec<String> = self.buffs.iter().map(|b| b.id.clone()).collect();
        for bid in buff_ids {
            if !self.has_buff(&bid) {
                continue;
            }
            if let Some(bdef) = db.buffs.get(&bid) {
                if let Some(steps) = bdef.hooks.get(hook_name) {
                    let owner = OwnerKind::Buff(bid);
                    self.exec_steps(steps, ctx, &owner, db);
                }
            }
        }

        // 3. Active artifacts / perks / instabilities / challenge coin items (`items.json`)
        let art_ids: Vec<String> = self.artifacts.iter().map(|a| a.id.clone()).collect();
        for aid in art_ids {
            if !self.has_artifact(&aid) {
                continue;
            }
            if let Some(adef) = db.items.get(&aid) {
                if let Some(steps) = adef.hooks.get(hook_name) {
                    let owner = OwnerKind::Artifact(aid);
                    self.exec_steps(steps, ctx, &owner, db);
                }
            }
        }

        // 4. Active board pets (`cards.json` top-level hooks AND `pet_passive` hooks!)
        let pet_entries: Vec<(usize, String, i32, i32)> = self
            .pets
            .iter()
            .map(|p| (p.slot, p.card_code.clone(), p.ap, p.base_ap))
            .collect();
        for (slot, code, ap, base_ap) in pet_entries {
            // A pet's own `on_weave` / `on_unravel` uses `on_weave_self` / `on_unravel_self`;
            // `pet_passive.on_weave` / `on_unravel` only reacts to OTHER pets!
            if matches!(hook_name, "on_weave" | "on_unravel") && ctx.pet_slot == Some(slot) {
                continue;
            }
            if let Some((_, var)) = db.lookup_card(&code) {
                let top_steps = var.hook(hook_name);
                let passive_steps = var.pet_passive_hook(hook_name);
                if !top_steps.is_empty() || !passive_steps.is_empty() {
                    let prev_slot = ctx.pet_slot;
                    let prev_ap = ctx.pet_ap;
                    let prev_bap = ctx.pet_base_ap;
                    let prev_eff_slot = ctx.effect_pet_slot;
                    ctx.effect_pet_slot = prev_slot;
                    ctx.pet_slot = Some(slot);
                    ctx.pet_ap = ap;
                    ctx.pet_base_ap = base_ap;
                    let owner = OwnerKind::Pet(slot);
                    if !top_steps.is_empty() {
                        self.exec_steps(top_steps, ctx, &owner, db);
                    }
                    if !passive_steps.is_empty() {
                        self.exec_steps(passive_steps, ctx, &owner, db);
                    }
                    ctx.pet_slot = prev_slot;
                    ctx.pet_ap = prev_ap;
                    ctx.pet_base_ap = prev_bap;
                    ctx.effect_pet_slot = prev_eff_slot;
                }
            }
        }

        // 5. Active enemy Infest passive effects (`infest_effects`)
        let infest_jobs: Vec<(usize, usize, Vec<ScriptStep>)> = self
            .enemies
            .iter()
            .enumerate()
            .filter(|(_, e)| e.hp > 0)
            .flat_map(|(ei, e)| {
                e.infests.iter().enumerate().filter_map(move |(ii, inf)| {
                    inf.effects.get(hook_name).cloned().map(|steps| (ei, ii, steps))
                })
            })
            .collect();
        for (ei, ii, steps) in infest_jobs {
            if ei < self.enemies.len() && ii < self.enemies[ei].infests.len() && self.enemies[ei].hp > 0 {
                let prev_tgt = ctx.target_enemy;
                let prev_eff_tgt = ctx.effect_target_enemy;
                ctx.effect_target_enemy = prev_tgt;
                ctx.target_enemy = Some(ei);
                let owner = OwnerKind::Infest(ei, ii);
                self.exec_steps(&steps, ctx, &owner, db);
                ctx.target_enemy = prev_tgt;
                ctx.effect_target_enemy = prev_eff_tgt;
            }
        }

        ctx.depth -= 1;
    }

    fn exec_steps(&mut self, steps: &[ScriptStep], ctx: &mut ExecCtx, owner: &OwnerKind, db: &GameDb) {
        for step in steps {
            if !self.check_conditions(&step.conditions, ctx, owner, db) {
                continue;
            }
            // Handle `ready_once` consumption automatically
            if step.conditions.iter().any(|c| c.key == "ready_once") {
                self.set_owner_ready(owner, false);
            }
            // Handle cost-consuming conditions (`pet_ap_spend`, `clot`, `discharge`)!
            for c in &step.conditions {
                match c.key.as_str() {
                    "pet_ap_spend" => {
                        let spend = match c.val { CondVal::Int(x) => x, _ => 1 };
                        if let Some(slot) = ctx.pet_slot {
                            if let Some(p) = self.pets.iter_mut().find(|p| p.slot == slot) {
                                p.ap = (p.ap - spend).max(0);
                                ctx.pet_ap = p.ap;
                            }
                        }
                    }
                    "clot" => {
                        let base_need = match c.val { CondVal::Int(x) => x, _ => 1 };
                        let spend = (base_need - self.clot_discount(db)).max(1);
                        if let Some(ti) = ctx.target_enemy {
                            if let Some(e) = self.enemies.get_mut(ti) {
                                let actual = spend.min(e.bleed);
                                e.bleed = (e.bleed - actual).max(0);
                                let mut bctx = ExecCtx { target_enemy: Some(ti), amount: actual, depth: ctx.depth, ..Default::default() };
                                self.fire_hook("on_bleed_decrease", &mut bctx, db);
                            }
                        }
                    }
                    "discharge" => {
                        let spend = match c.val { CondVal::Int(x) => x, _ => 1 };
                        let actual = spend.min(self.overcharge);
                        self.overcharge -= actual;
                        let mut dctx = ExecCtx { amount: actual, depth: ctx.depth, ..Default::default() };
                        self.fire_hook("on_overcharge_decrease", &mut dctx, db);
                        if actual > 0 {
                            self.fire_hook("on_discharge", &mut dctx, db);
                        }
                    }
                    _ => {}
                }
            }

            let loops = step
                .loop_count
                .as_ref()
                .map(|le| self.eval_val(le, ctx, owner, db).clamp(0, 16))
                .unwrap_or(1);

            for _ in 0..loops {
                for op in &step.ops {
                    self.exec_op(op, ctx, owner, db);
                }
            }
        }
    }

    fn exec_op(&mut self, op: &ScriptOp, ctx: &mut ExecCtx, owner: &OwnerKind, db: &GameDb) {
        match op {
            ScriptOp::Do(sub) => self.exec_steps(sub, ctx, owner, db),
            ScriptOp::EffectsAdd(hooks) => self.temp_effects.push(TempEffect { hooks: hooks.clone() }),
            ScriptOp::EffectsClear => {
                self.temp_effects.pop();
            }
            ScriptOp::CounterSet(ve) => {
                let v = self.eval_val(ve, ctx, owner, db);
                self.set_owner_counter(owner, ctx, v);
            }
            ScriptOp::CounterInc(ve) => {
                let d = self.eval_val(ve, ctx, owner, db);
                let cur = self.owner_counter(owner, ctx);
                self.set_owner_counter(owner, ctx, cur + d);
            }
            ScriptOp::CounterDec(ve) => {
                let d = self.eval_val(ve, ctx, owner, db);
                let cur = self.owner_counter(owner, ctx);
                self.set_owner_counter(owner, ctx, (cur - d).max(0));
            }
            ScriptOp::ReadySet(r) => self.set_owner_ready(owner, *r),
            ScriptOp::Reset => {
                self.set_owner_counter(owner, ctx, 0);
                self.set_owner_ready(owner, true);
            }
            ScriptOp::ExtraSet { key, val, is_empty_list, arith_ops } => {
                if *is_empty_list {
                    self.set_owner_extra_list_empty(owner, key);
                } else if let Some(ve) = val {
                    let base_v = self.eval_val_f64(ve, ctx, owner, db);
                    let final_v = if arith_ops.is_empty() {
                        base_v
                    } else {
                        self.eval_arith_ops_f64(base_v, arith_ops, ctx, owner, db)
                    };
                    self.set_owner_extra_val(owner, key, ((final_v - 1e-9).ceil()) as i32);
                } else if !arith_ops.is_empty() {
                    let cur = self.owner_extra_val(owner, key) as f64;
                    let next = self.eval_arith_ops_f64(cur, arith_ops, ctx, owner, db);
                    self.set_owner_extra_val(owner, key, ((next - 1e-9).ceil()) as i32);
                } else {
                    self.set_owner_extra(owner, key.clone());
                }
            }
            ScriptOp::ExtraAdd { key, val } => {
                let resolved = if val == "card_number_clean" {
                    ctx.card_number_clean.clone()
                } else {
                    val.clone()
                };
                if !resolved.is_empty() {
                    self.push_owner_extra_list(owner, key, resolved);
                } else {
                    let mut cur = self.owner_extra(owner).to_string();
                    cur.push_str(key);
                    self.set_owner_extra(owner, cur);
                }
            }
            ScriptOp::StoredValueSet(ve) => {
                ctx.stored_value = self.eval_val(ve, ctx, owner, db);
            }
            ScriptOp::StoredValueInc(ve) => {
                ctx.stored_value += self.eval_val(ve, ctx, owner, db);
            }
            ScriptOp::EnemyValueSet { key, val } => {
                let v = self.eval_val(val, ctx, owner, db);
                if let Some(ti) = ctx.target_enemy {
                    if let Some(e) = self.enemies.get_mut(ti) {
                        if let Some(pair) = e.enemy_vals.iter_mut().find(|(k, _)| k == key) {
                            pair.1 = v;
                        } else {
                            e.enemy_vals.push((key.clone(), v));
                        }
                    }
                }
            }
            ScriptOp::Replace(code) => {
                ctx.replaced_code = Some(code.clone());
            }
            ScriptOp::SetUp(ve) => {
                self.set_up += self.eval_val(ve, ctx, owner, db).max(0);
            }
            ScriptOp::Locked => {
                ctx.locked = true;
            }
            ScriptOp::Trigger => {
                // Visual trigger marker (e.g. Dead Man's Drop `514`); record trigger count on owner
                let prev = self.owner_extra_val(owner, "_triggered");
                self.set_owner_extra_val(owner, "_triggered", prev + 1);
            }

            // === Damage & Defense ===
            ScriptOp::Damage { val, times, aoe, random, with_rage, with_fatigue, target_override, aoe_check } => {
                let base = self.eval_val(val, ctx, owner, db);
                let n_hits = self.eval_val(times, ctx, owner, db).clamp(1, 20);
                let bypass_immune = target_override
                    .as_deref()
                    .map(|s| s.trim_start_matches('^') == "enemy_highest_hp_bypass_immune")
                    .unwrap_or(false);
                for _ in 0..n_hits {
                    if *aoe {
                        let targets = self.aoe_enemy_indices(aoe_check.as_ref(), ctx.target_enemy);
                        for i in targets {
                            self.deal_damage_to_enemy(i, base, *with_rage && ctx.is_attack, ctx.is_attack, *with_fatigue, bypass_immune, ctx, db);
                        }
                    } else if *random {
                        let alive: Vec<usize> = self.legal_attack_targets();
                        if !alive.is_empty() {
                            let pick = alive[(self.rng.next_u32() as usize) % alive.len()];
                            self.deal_damage_to_enemy(pick, base, *with_rage && ctx.is_attack, ctx.is_attack, *with_fatigue, bypass_immune, ctx, db);
                        }
                    } else {
                        let resolved_t = target_override
                            .as_deref()
                            .and_then(|spec| self.resolve_target_override(spec, ctx))
                            .or(ctx.target_enemy);
                        if let Some(t) = resolved_t {
                            self.deal_damage_to_enemy(t, base, *with_rage && ctx.is_attack, ctx.is_attack, *with_fatigue, bypass_immune, ctx, db);
                        }
                    }
                }
            }
            ScriptOp::DamagePlayer(ve) => {
                let dmg = self.eval_val(ve, ctx, owner, db).max(0);
                if dmg > 0 {
                    self.hp -= dmg;
                    let mut hctx = ExecCtx { amount: dmg, depth: ctx.depth, ..Default::default() };
                    self.fire_hook("on_hp_loss", &mut hctx, db);
                    self.fire_hook("on_damage_player", &mut hctx, db);
                    for e in &mut self.enemies {
                        if e.hp > 0 && e.passive == "corrupted_visions" && e.passive != "do_it_once_do_it_right" {
                            e.frenzy += 1;
                        }
                    }
                    if self.hp <= 0 {
                        self.try_player_death_save(ctx.depth, db);
                    }
                }
            }
            ScriptOp::Block { val, from_card_play } => {
                let b = self.eval_val(val, ctx, owner, db).max(0);
                self.apply_block(b, *from_card_play, false, ctx.depth, db);
            }
            ScriptOp::DelayBlock(ve) => {
                let b = self.eval_val(ve, ctx, owner, db).max(0);
                if b > 0 {
                    self.delay_block += b;
                    let mut bctx = ExecCtx { amount: b, from_delay_block: true, depth: ctx.depth, ..Default::default() };
                    self.fire_hook("on_delay_block", &mut bctx, db);
                }
            }
            ScriptOp::DelayBlockDec(ve) => {
                let b = self.eval_val(ve, ctx, owner, db).max(0);
                self.delay_block = (self.delay_block - b).max(0);
            }
            ScriptOp::DelayDelayBlock(ve) => {
                self.delay_delay_block += self.eval_val(ve, ctx, owner, db).max(0);
            }
            ScriptOp::DelayDelayBlockClear => {
                self.delay_delay_block = 0;
            }
            ScriptOp::Heal(ve) => {
                let h = self.eval_val(ve, ctx, owner, db).max(0);
                self.hp = (self.hp + h).min(self.max_hp);
            }
            ScriptOp::ThreatTrigger => {
                let raw_t = self.threat.max(0);
                let t = if self.vulnerable_player > 0 && raw_t > 0 {
                    ((raw_t as f64) * 1.5 - 1e-9).ceil() as i32
                } else {
                    raw_t
                };
                if t > 0 {
                    self.hp -= t;
                    self.threat = 0;
                    let mut hctx = ExecCtx { amount: t, depth: ctx.depth, ..Default::default() };
                    self.fire_hook("on_threat_trigger", &mut hctx, db);
                    self.fire_hook("on_hp_loss", &mut hctx, db);
                    if self.hp <= 0 {
                        self.try_player_death_save(ctx.depth, db);
                    }
                }
            }
            ScriptOp::ThreatClear => {
                self.threat = 0;
            }
            ScriptOp::EchoWall(ve) => {
                let v = self.eval_val(ve, ctx, owner, db).max(0);
                self.echo_wall += v;
                let mut hctx = ExecCtx { amount: v, from_echo_wall: true, depth: ctx.depth, ..Default::default() };
                self.fire_hook("on_echo_wall_increase", &mut hctx, db);
            }
            ScriptOp::EchoWallClear => self.echo_wall = 0,
            ScriptOp::Stealth(ve) => self.stealth += self.eval_val(ve, ctx, owner, db).max(0),

            // === Resources & Buffs ===
            ScriptOp::EnergyInc(ve) => {
                let e = self.eval_val(ve, ctx, owner, db);
                let cap = self.compute_max_energy(db);
                self.energy = (self.energy + e).clamp(0, cap);
            }
            ScriptOp::EnergyDec(ve) => {
                let e = self.eval_val(ve, ctx, owner, db).max(0);
                self.energy = (self.energy - e).max(0);
                let mut hctx = ExecCtx { amount: e, depth: ctx.depth, ..Default::default() };
                self.fire_hook("on_energy_decrease", &mut hctx, db);
                self.fire_hook("on_energy_decrease_post", &mut hctx, db);
            }
            ScriptOp::MaxEnergyInc(ve) => {
                self.max_energy = (self.max_energy + self.eval_val(ve, ctx, owner, db)).max(1);
            }
            ScriptOp::Overcharge(ve) => {
                let oc = self.eval_val(ve, ctx, owner, db);
                match oc.cmp(&0) {
                    std::cmp::Ordering::Greater => {
                        self.overcharge += oc;
                        let mut hctx = ExecCtx { amount: oc, depth: ctx.depth, ..Default::default() };
                        self.fire_hook("on_overcharge_increase", &mut hctx, db);
                    }
                    std::cmp::Ordering::Less => {
                        let dec = (-oc).min(self.overcharge);
                        self.overcharge -= dec;
                        let mut hctx = ExecCtx { amount: dec, depth: ctx.depth, ..Default::default() };
                        self.fire_hook("on_overcharge_decrease", &mut hctx, db);
                        if dec > 0 {
                            self.fire_hook("on_discharge", &mut hctx, db);
                        }
                    }
                    std::cmp::Ordering::Equal => {}
                }
            }
            ScriptOp::Rage(ve) => {
                let r = self.eval_val(ve, ctx, owner, db);
                self.rage += r;
                if self.has_enemy_passive("gloom") {
                    self.rage = self.rage.min(25);
                }
                if r > 0 {
                    let mut hctx = ExecCtx { amount: r, depth: ctx.depth, ..Default::default() };
                    self.fire_hook("on_rage_increase", &mut hctx, db);
                }
            }
            ScriptOp::RageDec(ve) => {
                self.rage = (self.rage - self.eval_val(ve, ctx, owner, db).max(0)).max(0);
            }
            ScriptOp::DelayRage(ve) => {
                let r = self.eval_val(ve, ctx, owner, db);
                self.delay_rage += r;
                if r > 0 {
                    let mut hctx = ExecCtx { amount: r, from_delay_rage: true, depth: ctx.depth, ..Default::default() };
                    self.fire_hook("on_delay_rage_increase", &mut hctx, db);
                }
            }
            ScriptOp::ComboInc(ve) => {
                let c = self.eval_val(ve, ctx, owner, db).max(0);
                let cmax = self.compute_combo_max(db);
                self.combo = (self.combo + c).min(cmax);
                if c > 0 {
                    let mut hctx = ExecCtx { amount: c, depth: ctx.depth, ..Default::default() };
                    self.fire_hook("on_combo_increase", &mut hctx, db);
                    self.fire_hook("on_combo_increase_post", &mut hctx, db);
                }
            }
            ScriptOp::ComboDec(ve) => {
                let c = self.eval_val(ve, ctx, owner, db).max(0);
                self.combo = (self.combo - c).max(0);
                let mut hctx = ExecCtx { amount: c, depth: ctx.depth, ..Default::default() };
                self.fire_hook("on_combo_decrease_post", &mut hctx, db);
            }
            ScriptOp::SoultitheInc(ve) => {
                let x = self.eval_val(ve, ctx, owner, db).max(0);
                if x > 0 {
                    self.soultithe += x;
                    let mut hctx = ExecCtx { amount: x, from_soultithe: true, depth: ctx.depth, ..Default::default() };
                    self.fire_hook("on_soultithe_increase", &mut hctx, db);
                    self.fire_hook("on_corruption_increase", &mut hctx, db);
                    if !self.corruption_locked && !hctx.locked {
                        self.corruption += x;
                        self.fire_hook("on_corruption_increase_post", &mut hctx, db);
                    }
                }
            }
            ScriptOp::SoultitheDec(ve) => {
                let x = self.eval_val(ve, ctx, owner, db).max(0);
                self.soultithe = (self.soultithe - x).max(0);
                let mut hctx = ExecCtx { amount: x, from_soultithe: true, depth: ctx.depth, ..Default::default() };
                self.fire_hook("on_soultithe_decrease", &mut hctx, db);
            }
            ScriptOp::CorruptionInc(ve) => {
                let x = self.eval_val(ve, ctx, owner, db).max(0);
                if x > 0 {
                    let mut hctx = ExecCtx { amount: x, depth: ctx.depth, ..Default::default() };
                    self.fire_hook("on_corruption_increase", &mut hctx, db);
                    if !self.corruption_locked && !hctx.locked {
                        self.corruption += x;
                        self.fire_hook("on_corruption_increase_post", &mut hctx, db);
                    }
                }
            }
            ScriptOp::CorruptionDec(ve) => {
                self.corruption = (self.corruption - self.eval_val(ve, ctx, owner, db).max(0)).max(0);
            }
            ScriptOp::DeathStrikeInc(ve) => {
                self.death_strike += self.eval_val(ve, ctx, owner, db).max(0);
            }
            ScriptOp::VoidCoinAdd(ve) => {
                self.void_coins += self.eval_val(ve, ctx, owner, db).max(0);
            }
            ScriptOp::BuffAdd { id, counter, ready, extra_vals } => {
                let cnt = counter.as_ref().map(|c| self.eval_val(c, ctx, owner, db)).unwrap_or(1);
                if let Some(b) = self.buffs.iter_mut().find(|b| b.id == *id) {
                    b.counter += cnt;
                    if let Some(r) = ready { b.ready = *r; }
                    for (ek, ev) in extra_vals {
                        if let Some(p) = b.extra_vals.iter_mut().find(|(k, _)| k == ek) {
                            p.1 = *ev;
                        } else {
                            b.extra_vals.push((ek.clone(), *ev));
                        }
                    }
                } else {
                    self.buffs.push(SimBuff {
                        id: id.clone(),
                        counter: cnt,
                        ready: ready.unwrap_or(true),
                        extra: String::new(),
                        extra_vals: extra_vals.clone(),
                        extra_lists: Vec::new(),
                    });
                }
            }
            ScriptOp::BuffDelete(id) => {
                self.buffs.retain(|b| b.id != *id);
            }
            ScriptOp::ItemDelete(id) => {
                self.artifacts.retain(|a| a.id != *id);
            }

            // === Card Flow ===
            ScriptOp::CardDraw(ve) => {
                let n = self.eval_val(ve, ctx, owner, db);
                self.draw_cards(n, db);
            }
            ScriptOp::BonusDraw(ve) => {
                self.bonus_draw += self.eval_val(ve, ctx, owner, db).max(0);
            }
            ScriptOp::DelayDraw(ve) => {
                self.delay_draw += self.eval_val(ve, ctx, owner, db).max(0);
            }
            ScriptOp::Discard { val, .. } => {
                let n = self.eval_val(val, ctx, owner, db).clamp(0, 12) as usize;
                for _ in 0..n {
                    if let Some(idx) = self.pick_best_discard_index(db) {
                        self.discard_hand_card(idx, true, ctx.depth, db);
                    }
                }
            }
            ScriptOp::DiscardHand => {
                while !self.hand.is_empty() {
                    self.discard_hand_card(0, true, ctx.depth, db);
                }
            }
            ScriptOp::DiscardDeck => {
                while !self.deck.is_empty() {
                    let c = self.deck.remove(0);
                    if !self.foreseen_deck.is_empty() { self.foreseen_deck.remove(0); }
                    self.discard.push(c);
                }
            }
            ScriptOp::Sift { val, .. } => {
                let n = self.eval_val(val, ctx, owner, db).clamp(0, 12) as usize;
                let mut hctx = ExecCtx { amount: n as i32, depth: ctx.depth, ..Default::default() };
                self.fire_hook("on_sift", &mut hctx, db);
                for _ in 0..n {
                    if self.deck.is_empty() { self.reshuffle_discard(db); }
                    if !self.deck.is_empty() {
                        // Sift discards weak top cards and keeps strong ones!
                        let top = &self.deck[0];
                        if self.card_intrinsic_value(top, db) < 4.5 {
                            let c = self.deck.remove(0);
                            if !self.foreseen_deck.is_empty() { self.foreseen_deck.remove(0); }
                            self.discard.push(c);
                        }
                    }
                }
                self.fire_hook("on_sift_post", &mut hctx, db);
            }
            ScriptOp::Foresight(ve) => {
                let n = self.eval_val(ve, ctx, owner, db).clamp(0, 12) as usize;
                let mut hctx = ExecCtx { amount: n as i32, depth: ctx.depth, ..Default::default() };
                self.fire_hook("on_foresight", &mut hctx, db);
                for i in 0..n {
                    if i < self.foreseen_deck.len() {
                        self.foreseen_deck[i] = true;
                    }
                }
            }
            ScriptOp::Vision(ve) => {
                // Official rule: Choose `n` card(s) from DISCARD to place on top of Deck!
                let n = self.eval_val(ve, ctx, owner, db).clamp(0, 12) as usize;
                let mut hctx = ExecCtx { amount: n as i32, depth: ctx.depth, ..Default::default() };
                self.fire_hook("on_vision", &mut hctx, db);
                for _ in 0..n {
                    if self.discard.is_empty() {
                        break;
                    }
                    let best = (0..self.discard.len())
                        .max_by(|&a, &b| {
                            self.card_intrinsic_value(&self.discard[a], db)
                                .partial_cmp(&self.card_intrinsic_value(&self.discard[b], db))
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .unwrap_or(0);
                    let c = self.discard.remove(best);
                    self.deck.insert(0, c);
                    self.foreseen_deck.insert(0, false);
                }
                self.fire_hook("on_vision_post", &mut hctx, db);
            }
            ScriptOp::Recur { val, random, top, filter } => {
                let n = self.eval_val(val, ctx, owner, db).clamp(0, 10) as usize;
                for _ in 0..n {
                    if self.hand.len() >= self.hand_limit || self.discard.is_empty() { break; }
                    let matching: Vec<usize> = self
                        .discard
                        .iter()
                        .enumerate()
                        .filter(|(_, code)| filter.as_ref().map(|f| self.matches_filter(code, false, f, db)).unwrap_or(true))
                        .map(|(i, _)| i)
                        .collect();
                    if matching.is_empty() { break; }
                    let chosen = if *top {
                        *matching.last().unwrap()
                    } else if *random {
                        matching[(self.rng.next_u32() as usize) % matching.len()]
                    } else {
                        *matching
                            .iter()
                            .max_by(|&&a, &&b| {
                                self.card_intrinsic_value(&self.discard[a], db)
                                    .partial_cmp(&self.card_intrinsic_value(&self.discard[b], db))
                                    .unwrap_or(std::cmp::Ordering::Equal)
                            })
                            .unwrap()
                    };
                    let code = self.discard.remove(chosen);
                    self.add_card_to_hand_inner(code, false, false, false, ctx.depth, db);
                    let mut hctx = ExecCtx { depth: ctx.depth, ..Default::default() };
                    self.fire_hook("on_recur", &mut hctx, db);
                }
            }
            ScriptOp::DeckToHand { val, filter } => {
                let n = self.eval_val(val, ctx, owner, db).clamp(0, 10) as usize;
                for _ in 0..n {
                    if self.hand.len() >= self.hand_limit || self.deck.is_empty() { break; }
                    let matching: Vec<usize> = self
                        .deck
                        .iter()
                        .enumerate()
                        .filter(|(i, code)| {
                            let is_f = *self.foreseen_deck.get(*i).unwrap_or(&false);
                            filter.as_ref().map(|f| self.matches_filter(code, is_f, f, db)).unwrap_or(true)
                        })
                        .map(|(i, _)| i)
                        .collect();
                    if matching.is_empty() { break; }
                    let chosen = *matching
                        .iter()
                        .max_by(|&&a, &&b| {
                            self.card_intrinsic_value(&self.deck[a], db)
                                .partial_cmp(&self.card_intrinsic_value(&self.deck[b], db))
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .unwrap();
                    let code = self.deck.remove(chosen);
                    let f = if chosen < self.foreseen_deck.len() { self.foreseen_deck.remove(chosen) } else { false };
                    let mut sc = SimCard::from_code(code.clone(), db);
                    sc.foreseen = f;
                    let ce = self.card_energy(&sc, db);
                    let base_e = db.lookup_card(&code).map(|(_, v)| v.energy).unwrap_or(1);
                    self.hand.push(sc);
                    let mut dctx = ExecCtx {
                        card_code: Some(code.clone()),
                        card_number_clean: parse_card_code(&code).id,
                        card_energy: ce,
                        card_base_energy: base_e,
                        card_foreseen: f,
                        depth: ctx.depth,
                        ..Default::default()
                    };
                    self.fire_hook("on_deck_to_hand", &mut dctx, db);
                }
            }
            ScriptOp::DeckForeseenToHand => {
                let mut i = 0;
                while i < self.deck.len() && self.hand.len() < self.hand_limit {
                    if *self.foreseen_deck.get(i).unwrap_or(&false) {
                        let code = self.deck.remove(i);
                        self.foreseen_deck.remove(i);
                        let mut sc = SimCard::from_code(code.clone(), db);
                        sc.foreseen = true;
                        let ce = self.card_energy(&sc, db);
                        self.hand.push(sc);
                        let mut dctx = ExecCtx {
                            card_code: Some(code.clone()),
                            card_number_clean: parse_card_code(&code).id,
                            card_energy: ce,
                            card_foreseen: true,
                            depth: ctx.depth,
                            ..Default::default()
                        };
                        self.fire_hook("on_deck_to_hand", &mut dctx, db);
                    } else {
                        i += 1;
                    }
                }
            }
            ScriptOp::FetchCard { card_code, to } => {
                // Handle both specific card_code fetch AND Puppy Stone (`fetch: true`, stone 35) via Adopted Puppy (`397`)!
                let is_puppy_fetch = card_code.is_empty() || card_code == "fetch" || card_code == "true";
                let matches_code = |c: &str| -> bool {
                    let p = parse_card_code(c);
                    if is_puppy_fetch {
                        p.void_stone
                            .as_ref()
                            .and_then(|sid| db.void_stones.get(sid))
                            .map(|s| s.fetch)
                            .unwrap_or(false)
                    } else {
                        p.id == parse_card_code(card_code).id
                    }
                };
                let fetched = if let Some(pos) = self.deck.iter().position(|c| matches_code(c)) {
                    let code = self.deck.remove(pos);
                    if pos < self.foreseen_deck.len() { self.foreseen_deck.remove(pos); }
                    Some(code)
                } else if is_puppy_fetch {
                    self.discard.iter().position(|c| matches_code(c)).map(|pos| self.discard.remove(pos))
                } else {
                    None
                };
                if let Some(code) = fetched {
                    if to == "hand" || is_puppy_fetch {
                        self.add_card_to_hand_inner(code, false, false, false, ctx.depth, db);
                    } else {
                        self.discard.push(code);
                    }
                }
            }
            ScriptOp::CardToHand { card_code, count, volatile, expel, upgraded } => {
                let n = self.eval_val(count, ctx, owner, db).clamp(0, 12);
                let resolved = if card_code == "^duplicate" {
                    ctx.duplicate_code.clone().or_else(|| ctx.card_code.clone()).unwrap_or_default()
                } else {
                    card_code.clone()
                };
                if !resolved.is_empty() {
                    for _ in 0..n {
                        self.add_card_to_hand_inner(resolved.clone(), *volatile, *expel, *upgraded, ctx.depth, db);
                    }
                }
            }
            ScriptOp::CardToDeck { card_code, count, bottom, rigged } => {
                let n = self.eval_val(count, ctx, owner, db).clamp(0, 12);
                let resolved = if card_code == "^duplicate" {
                    ctx.duplicate_code.clone().or_else(|| ctx.card_code.clone()).unwrap_or_default()
                } else {
                    card_code.clone()
                };
                if !resolved.is_empty() {
                    for _ in 0..n {
                        if *rigged || !*bottom {
                            self.deck.insert(0, resolved.clone());
                            self.foreseen_deck.insert(0, false);
                        } else {
                            self.deck.push(resolved.clone());
                            self.foreseen_deck.push(false);
                        }
                    }
                }
            }
            ScriptOp::CardToDiscard { card_code, count } => {
                let n = self.eval_val(count, ctx, owner, db).clamp(0, 12);
                let resolved = if card_code == "^duplicate" {
                    ctx.duplicate_code.clone().or_else(|| ctx.card_code.clone()).unwrap_or_default()
                } else {
                    card_code.clone()
                };
                if !resolved.is_empty() {
                    for _ in 0..n {
                        self.discard.push(resolved.clone());
                    }
                }
            }
            ScriptOp::RandomCardToHand { count, volatile, .. } => {
                let n = self.eval_val(count, ctx, owner, db).clamp(0, 6);
                for _ in 0..n {
                    self.add_card_to_hand_inner("v097[0]".to_string(), *volatile, false, false, ctx.depth, db);
                }
            }
            ScriptOp::CardSelect { count, from, action, filter, add_copies, to, upgrade, volatile, expel, discard, pet_ap_inc, .. } => {
                let n = self.eval_val(count, ctx, owner, db).clamp(0, 6) as usize;
                let pet_inc = pet_ap_inc.as_ref().map(|e| self.eval_val(e, ctx, owner, db)).unwrap_or(0);
                let eff_expel = *expel || action.as_deref() == Some("expel");
                let eff_discard = *discard || action.as_deref() == Some("discard");
                let eff_to = to.as_deref().or(match action.as_deref() {
                    Some("vision") => Some("deck"),
                    Some("recur") => Some("hand"),
                    _ => None,
                });
                for _ in 0..n {
                    if from.contains("hand") {
                        let cands: Vec<usize> = self
                            .hand
                            .iter()
                            .enumerate()
                            .filter(|(_, c)| filter.as_ref().map(|f| self.matches_filter(&c.code, c.foreseen, f, db)).unwrap_or(true))
                            .map(|(i, _)| i)
                            .collect();
                        if cands.is_empty() { break; }
                        let pick_bad = eff_discard || eff_expel;
                        let idx = if pick_bad {
                            *cands.iter().min_by(|&&a, &&b| {
                                self.card_intrinsic_value(&self.hand[a].code, db)
                                    .partial_cmp(&self.card_intrinsic_value(&self.hand[b].code, db))
                                    .unwrap_or(std::cmp::Ordering::Equal)
                            }).unwrap()
                        } else {
                            *cands.iter().max_by(|&&a, &&b| {
                                self.card_intrinsic_value(&self.hand[a].code, db)
                                    .partial_cmp(&self.card_intrinsic_value(&self.hand[b].code, db))
                                    .unwrap_or(std::cmp::Ordering::Equal)
                            }).unwrap()
                        };
                        let code = self.hand[idx].code.clone();
                        if *upgrade {
                            self.hand[idx].upgraded = true;
                            self.hand[idx].code = format!("{}[1]", self.hand[idx].id);
                        }
                        if *volatile {
                            self.hand[idx].volatile_card = true;
                        }
                        if pet_inc != 0 {
                            self.hand[idx].pet_ap_buff += pet_inc;
                        }
                        for cp in add_copies {
                            for _ in 0..cp.count.max(1) {
                                match cp.to.as_str() {
                                    "hand" => self.add_card_to_hand_inner(code.clone(), cp.volatile, cp.expel, false, ctx.depth, db),
                                    "deck" => { self.deck.insert(0, code.clone()); self.foreseen_deck.insert(0, false); }
                                    _ => self.discard.push(code.clone()),
                                }
                            }
                        }
                        if eff_expel {
                            let c = self.hand.remove(idx);
                            self.expel.push(c.code);
                            let mut hctx = ExecCtx { depth: ctx.depth, ..Default::default() };
                            self.fire_hook("on_card_expel", &mut hctx, db);
                        } else if eff_discard {
                            self.discard_hand_card(idx, true, ctx.depth, db);
                        }
                    } else {
                        let mut pool: Vec<(bool, usize, String)> = Vec::new();
                        if from.contains("deck") {
                            for (i, c) in self.deck.iter().enumerate() {
                                let is_f = *self.foreseen_deck.get(i).unwrap_or(&false);
                                if filter.as_ref().map(|f| self.matches_filter(c, is_f, f, db)).unwrap_or(true) {
                                    pool.push((true, i, c.clone()));
                                }
                            }
                        }
                        if from.contains("discard") {
                            for (i, c) in self.discard.iter().enumerate() {
                                if filter.as_ref().map(|f| self.matches_filter(c, false, f, db)).unwrap_or(true) {
                                    pool.push((false, i, c.clone()));
                                }
                            }
                        }
                        if pool.is_empty() { break; }
                        let best = if eff_expel {
                            pool.into_iter().min_by(|a, b| {
                                self.card_intrinsic_value(&a.2, db)
                                    .partial_cmp(&self.card_intrinsic_value(&b.2, db))
                                    .unwrap_or(std::cmp::Ordering::Equal)
                            }).unwrap()
                        } else {
                            pool.into_iter().max_by(|a, b| {
                                self.card_intrinsic_value(&a.2, db)
                                    .partial_cmp(&self.card_intrinsic_value(&b.2, db))
                                    .unwrap_or(std::cmp::Ordering::Equal)
                            }).unwrap()
                        };
                        let code = best.2;
                        for cp in add_copies {
                            for _ in 0..cp.count.max(1) {
                                match cp.to.as_str() {
                                    "hand" => self.add_card_to_hand_inner(code.clone(), cp.volatile, cp.expel, false, ctx.depth, db),
                                    "deck" => { self.deck.insert(0, code.clone()); self.foreseen_deck.insert(0, false); }
                                    _ => self.discard.push(code.clone()),
                                }
                            }
                        }
                        if eff_expel {
                            if best.0 {
                                self.deck.remove(best.1);
                                if best.1 < self.foreseen_deck.len() { self.foreseen_deck.remove(best.1); }
                            } else {
                                self.discard.remove(best.1);
                            }
                            self.expel.push(code);
                            let mut hctx = ExecCtx { depth: ctx.depth, ..Default::default() };
                            self.fire_hook("on_card_expel", &mut hctx, db);
                        } else if let Some(dest) = eff_to {
                            if best.0 {
                                self.deck.remove(best.1);
                                if best.1 < self.foreseen_deck.len() { self.foreseen_deck.remove(best.1); }
                            } else {
                                self.discard.remove(best.1);
                            }
                            if dest == "hand" {
                                self.add_card_to_hand_inner(code, *volatile, false, *upgrade, ctx.depth, db);
                            } else if dest == "deck" {
                                self.deck.insert(0, code);
                                self.foreseen_deck.insert(0, false);
                            } else {
                                self.discard.push(code);
                            }
                        }
                    }
                }
            }
            ScriptOp::ExpelSelf => ctx.override_dest = Some("expel".to_string()),
            ScriptOp::ExpelHand => {
                while let Some(c) = self.hand.pop() {
                    self.expel.push(c.code);
                    let mut hctx = ExecCtx { depth: ctx.depth, ..Default::default() };
                    self.fire_hook("on_card_expel", &mut hctx, db);
                }
            }
            ScriptOp::ExpelAfflictionsAll => {
                let is_aff = |code: &str| db.lookup_card(code).map(|(d, _)| d.card_type == CardType::Affliction || d.card_type == CardType::Void).unwrap_or(false);
                self.hand.retain(|c| !is_aff(&c.code));
                let mut i = 0;
                while i < self.deck.len() {
                    if is_aff(&self.deck[i]) {
                        self.deck.remove(i);
                        if i < self.foreseen_deck.len() { self.foreseen_deck.remove(i); }
                    } else { i += 1; }
                }
                self.discard.retain(|c| !is_aff(c));
            }
            ScriptOp::Rebound => {
                if ctx.override_dest.is_none() {
                    ctx.override_dest = Some("rebound".to_string());
                }
            }
            ScriptOp::Ghost => {
                if let Some(ref cc) = ctx.card_code {
                    let mut sc = SimCard::from_code(cc.clone(), db);
                    sc.void_stone = None;
                    sc.foreseen = false;
                    sc.rebounded_this_turn = true;
                    sc.stone_used_this_turn = true;
                    sc.volatile_card = true;
                    if self.hand.len() < self.hand_limit {
                        self.hand.push(sc);
                    }
                }
            }
            ScriptOp::ReturnToHand => ctx.override_dest = Some("hand".to_string()),
            ScriptOp::ReturnToTopDeck => ctx.override_dest = Some("top_deck".to_string()),
            ScriptOp::ReturnToBottomDeck => ctx.override_dest = Some("bottom_deck".to_string()),
            ScriptOp::HandToBottomDeck(ve) => {
                let n = self.eval_val(ve, ctx, owner, db).clamp(0, 10) as usize;
                for _ in 0..n {
                    if let Some(idx) = self.pick_best_discard_index(db) {
                        let c = self.hand.remove(idx);
                        self.deck.push(c.code);
                        self.foreseen_deck.push(c.foreseen);
                    }
                }
            }
            ScriptOp::DeckAndDiscardSwap => {
                std::mem::swap(&mut self.deck, &mut self.discard);
                self.foreseen_deck = vec![false; self.deck.len()];
            }
            ScriptOp::CloneCard => {
                // Official rule: Clone adds a copy of this card to DISCARD (not hand)!
                if let Some(ref cc) = ctx.card_code {
                    self.discard.push(cc.clone());
                }
            }
            ScriptOp::UpgradeCard => {
                if let Some(ref cc) = ctx.card_code {
                    let p = parse_card_code(cc);
                    ctx.card_code = Some(format!("{}[1]", p.id));
                    ctx.card_upgraded = true;
                }
            }
            ScriptOp::UpgradeHand => {
                for c in &mut self.hand {
                    c.upgraded = true;
                    c.code = format!("{}[1]", c.id);
                }
            }
            ScriptOp::UpgradeDeck => {
                for code in &mut self.deck {
                    let p = parse_card_code(code);
                    *code = format!("{}[1]", p.id);
                }
            }
            ScriptOp::UpgradeAllCards => {
                for c in &mut self.hand { c.upgraded = true; c.code = format!("{}[1]", c.id); }
                for code in &mut self.deck { let p = parse_card_code(code); *code = format!("{}[1]", p.id); }
                for code in &mut self.discard { let p = parse_card_code(code); *code = format!("{}[1]", p.id); }
            }
            ScriptOp::UpgradeAllPets => {
                for p in &mut self.pets {
                    let parsed = parse_card_code(&p.card_code);
                    if !parsed.upgraded {
                        p.card_code = format!("{}[1]", parsed.id);
                        if let Some((_, v)) = db.lookup_card(&p.card_code) {
                            let diff = (v.pet_ap - p.base_ap).max(0);
                            p.base_ap = v.pet_ap;
                            p.ap += diff;
                        }
                    }
                }
            }
            ScriptOp::RigCard => {
                ctx.override_dest = Some("top_deck".to_string());
            }
            ScriptOp::CardAddForesight => {
                if let Some(c) = self.hand.first_mut() { c.foreseen = true; }
            }
            ScriptOp::CardAddVoidStone { stone, scope } => {
                if let Some(stone_id) = Self::resolve_void_stone_id(stone, ctx) {
                    let is_inert_stone = db.void_stones.get(&stone_id).map(|s| s.inert).unwrap_or(false);
                    let can_socket_card = |code: &str, existing: &Option<String>| -> bool {
                        if existing.is_some() { return false; }
                        db.lookup_card(code)
                            .map(|(d, _)| !matches!(d.card_type, CardType::Affliction | CardType::Void))
                            .unwrap_or(false)
                    };
                    match scope.as_str() {
                        "all" => {
                            for c in &mut self.hand {
                                if can_socket_card(&c.code, &c.void_stone) {
                                    if let Some(nc) = Self::socket_void_stone_on_code(&c.code, &stone_id) {
                                        c.code = nc;
                                        c.void_stone = Some(stone_id.clone());
                                        if is_inert_stone { c.inert_active = true; }
                                    }
                                }
                            }
                            for code in &mut self.deck {
                                let p = parse_card_code(code);
                                if can_socket_card(code, &p.void_stone) {
                                    if let Some(nc) = Self::socket_void_stone_on_code(code, &stone_id) {
                                        *code = nc;
                                    }
                                }
                            }
                            for code in &mut self.discard {
                                let p = parse_card_code(code);
                                if can_socket_card(code, &p.void_stone) {
                                    if let Some(nc) = Self::socket_void_stone_on_code(code, &stone_id) {
                                        *code = nc;
                                    }
                                }
                            }
                        }
                        "deck_random" => {
                            let cands: Vec<usize> = self
                                .deck
                                .iter()
                                .enumerate()
                                .filter(|(_, code)| can_socket_card(code, &parse_card_code(code).void_stone))
                                .map(|(i, _)| i)
                                .collect();
                            if !cands.is_empty() {
                                let pick = cands[(self.rng.next_u32() as usize) % cands.len()];
                                if let Some(nc) = Self::socket_void_stone_on_code(&self.deck[pick], &stone_id) {
                                    self.deck[pick] = nc;
                                }
                            }
                        }
                        "random" => {
                            let cands: Vec<usize> = self
                                .hand
                                .iter()
                                .enumerate()
                                .filter(|(_, c)| can_socket_card(&c.code, &c.void_stone))
                                .map(|(i, _)| i)
                                .collect();
                            if !cands.is_empty() {
                                let pick = cands[(self.rng.next_u32() as usize) % cands.len()];
                                if let Some(nc) = Self::socket_void_stone_on_code(&self.hand[pick].code, &stone_id) {
                                    self.hand[pick].code = nc;
                                    self.hand[pick].void_stone = Some(stone_id.clone());
                                    if is_inert_stone { self.hand[pick].inert_active = true; }
                                }
                            }
                        }
                        _ => {
                            // "self": newly drawn / foresight / unravelled / played card!
                            let mut applied = false;
                            if let Some(ref want_code) = ctx.card_code {
                                if let Some(c) = self.hand.iter_mut().rev().find(|c| c.code == *want_code && can_socket_card(&c.code, &c.void_stone)) {
                                    if let Some(nc) = Self::socket_void_stone_on_code(&c.code, &stone_id) {
                                        c.code = nc;
                                        c.void_stone = Some(stone_id.clone());
                                        if is_inert_stone { c.inert_active = true; }
                                        applied = true;
                                    }
                                }
                            }
                            if !applied {
                                if let Some(c) = self.hand.iter_mut().rev().find(|c| can_socket_card(&c.code, &c.void_stone)) {
                                    if let Some(nc) = Self::socket_void_stone_on_code(&c.code, &stone_id) {
                                        c.code = nc;
                                        c.void_stone = Some(stone_id.clone());
                                        if is_inert_stone { c.inert_active = true; }
                                        applied = true;
                                    }
                                }
                            }
                            if !applied {
                                // Played card already moved to discard (e.g. Crystal Lake Hand-me-down `515` on_card_post_play)
                                if let Some(last) = self.discard.last_mut() {
                                    let p = parse_card_code(last);
                                    if can_socket_card(last, &p.void_stone) {
                                        if let Some(nc) = Self::socket_void_stone_on_code(last, &stone_id) {
                                            *last = nc;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            ScriptOp::VoidStoneGainRandom | ScriptOp::PotionAddRandom => {}
            ScriptOp::VoidStoneTrigger { force } => {
                if let Some(ref sid) = ctx.card_void_stone.clone() {
                    if !*force && self.haunted > 0 {
                        self.haunted -= 1;
                    } else if let Some(st) = db.void_stones.get(sid) {
                        self.exec_steps(st.hook("on_play"), ctx, &OwnerKind::None, db);
                    }
                }
            }

            // === Enemy & Player Debuffs / DoTs ===
            ScriptOp::WeakInc { val, aoe, aoe_check } => {
                let x = self.eval_val(val, ctx, owner, db).max(0);
                self.apply_enemy_debuff(ctx.target_enemy, *aoe, aoe_check.as_ref(), "weak", x, ctx.depth, db);
            }
            ScriptOp::VulnInc { val, aoe, aoe_check } => {
                let x = self.eval_val(val, ctx, owner, db).max(0);
                self.apply_enemy_debuff(ctx.target_enemy, *aoe, aoe_check.as_ref(), "vulnerable", x, ctx.depth, db);
            }
            ScriptOp::SlowInc { val, aoe, aoe_check } => {
                let x = self.eval_val(val, ctx, owner, db).max(0);
                self.apply_enemy_debuff(ctx.target_enemy, *aoe, aoe_check.as_ref(), "slow", x, ctx.depth, db);
            }
            ScriptOp::BleedInc { val, aoe, random, aoe_check } => {
                let x = self.eval_val(val, ctx, owner, db).max(0);
                if *random {
                    let alive = self.legal_attack_targets();
                    if !alive.is_empty() {
                        let pick = alive[(self.rng.next_u32() as usize) % alive.len()];
                        self.apply_enemy_debuff(Some(pick), false, None, "bleed", x, ctx.depth, db);
                    }
                } else {
                    self.apply_enemy_debuff(ctx.target_enemy, *aoe, aoe_check.as_ref(), "bleed", x, ctx.depth, db);
                }
            }
            ScriptOp::BleedDec(ve) => {
                let x = self.eval_val(ve, ctx, owner, db).max(0);
                if let Some(ti) = ctx.target_enemy {
                    if let Some(e) = self.enemies.get_mut(ti) {
                        e.bleed = (e.bleed - x).max(0);
                        let mut hctx = ExecCtx { target_enemy: Some(ti), amount: x, depth: ctx.depth, ..Default::default() };
                        self.fire_hook("on_bleed_decrease", &mut hctx, db);
                    }
                }
            }
            ScriptOp::BleedTrigger { aoe } => {
                let targets: Vec<usize> = if *aoe {
                    (0..self.enemies.len()).filter(|&i| self.enemies[i].hp > 0).collect()
                } else {
                    ctx.target_enemy.into_iter().collect()
                };
                for ti in targets {
                    let bl = self.enemies.get(ti).map(|e| e.bleed).unwrap_or(0);
                    if bl > 0 {
                        let mut bctx = ExecCtx { target_enemy: Some(ti), amount: bl, from_bleed_trigger: true, depth: ctx.depth, ..Default::default() };
                        self.fire_hook("on_bleed_trigger", &mut bctx, db);
                        self.deal_direct_hp_damage_to_enemy(ti, bl, ctx.depth, db);
                        if self.enemies[ti].hp > 0 {
                            self.enemies[ti].bleed = (self.enemies[ti].bleed - 1).max(0);
                        }
                    }
                }
            }
            ScriptOp::BleedTransfer { multiplier } => {
                if let Some(ti) = ctx.target_enemy {
                    let bl = self.enemies.get(ti).map(|e| e.bleed).unwrap_or(0);
                    let transfer = ((bl as f64) * (*multiplier) - 1e-9).ceil() as i32;
                    if transfer > 0 {
                        for j in 0..self.enemies.len() {
                            if j != ti && self.enemies[j].hp > 0 {
                                self.enemies[j].bleed += transfer;
                                break;
                            }
                        }
                    }
                }
            }
            ScriptOp::ShockInc { val, aoe, aoe_check } => {
                let x = self.eval_val(val, ctx, owner, db).max(0);
                self.apply_enemy_debuff(ctx.target_enemy, *aoe, aoe_check.as_ref(), "shock", x, ctx.depth, db);
            }
            ScriptOp::ShockDeathTransfer(ve) => {
                let x = self.eval_val(ve, ctx, owner, db).max(0);
                for j in 0..self.enemies.len() {
                    if self.enemies[j].hp > 0 {
                        self.enemies[j].shock += x;
                        break;
                    }
                }
            }
            ScriptOp::Shii { val, aoe, random, aoe_check } => {
                let x = self.eval_val(val, ctx, owner, db).max(0);
                if *aoe {
                    let targets = self.aoe_enemy_indices(aoe_check.as_ref(), ctx.target_enemy);
                    for i in targets {
                        self.apply_shii_to_enemy(i, x, ctx.is_attack, ctx.depth, db);
                    }
                } else if *random {
                    let alive = self.legal_attack_targets();
                    if !alive.is_empty() {
                        let pick = alive[(self.rng.next_u32() as usize) % alive.len()];
                        self.apply_shii_to_enemy(pick, x, ctx.is_attack, ctx.depth, db);
                    }
                } else if let Some(t) = ctx.target_enemy {
                    self.apply_shii_to_enemy(t, x, ctx.is_attack, ctx.depth, db);
                }
            }
            ScriptOp::ShiiTransfer => {
                if let Some(ti) = ctx.target_enemy {
                    let sh = self.enemies.get(ti).map(|e| e.shii).unwrap_or(0);
                    if sh > 0 {
                        for j in 0..self.enemies.len() {
                            if j != ti && self.enemies[j].hp > 0 {
                                self.enemies[j].shii += sh;
                                break;
                            }
                        }
                        self.check_shii_kills(ctx.depth, db);
                    }
                }
            }
            ScriptOp::FutureStrike { val, times, aoe, random, aoe_check } => {
                let mut x = self.eval_val(val, ctx, owner, db).max(0);
                let base_times = self.eval_val(times, ctx, owner, db).max(1);
                if ctx.is_attack && self.rage != 0 {
                    let eff_rage = if self.has_enemy_passive("gloom") { self.rage.min(25) } else { self.rage };
                    x = ((x as f64) * ((100 + eff_rage).max(0) as f64) / 100.0 - 1e-9).ceil() as i32;
                }
                let targets: Vec<usize> = if *aoe {
                    self.aoe_enemy_indices(aoe_check.as_ref(), ctx.target_enemy)
                } else if *random {
                    let alive = self.legal_attack_targets();
                    if !alive.is_empty() {
                        vec![alive[(self.rng.next_u32() as usize) % alive.len()]]
                    } else {
                        Vec::new()
                    }
                } else {
                    ctx.target_enemy.into_iter().collect()
                };
                for ti in targets {
                    if ti < self.enemies.len() && self.enemies[ti].hp > 0 && !self.is_enemy_immune(ti) {
                        // Official Fatigue rule: increases number of times Future Strike is applied!
                        let total_apps = base_times + self.enemies[ti].fatigue.max(0);
                        let added = x * total_apps;
                        self.enemies[ti].future_strike += added;
                        let mut fctx = ExecCtx { target_enemy: Some(ti), amount: added, from_future_strike: true, depth: ctx.depth, ..Default::default() };
                        self.fire_hook("on_future_strike", &mut fctx, db);
                        self.fire_hook("on_future_strike_post", &mut fctx, db);
                    }
                }
            }
            ScriptOp::FutureStrikeTrigger => {
                for i in 0..self.enemies.len() {
                    if self.enemies[i].hp > 0 && self.enemies[i].future_strike > 0 {
                        let fs = self.enemies[i].future_strike;
                        self.enemies[i].future_strike = 0;
                        self.deal_direct_hp_damage_to_enemy(i, fs, ctx.depth, db);
                    }
                }
            }
            ScriptOp::FutureStrikeClear => {
                for e in &mut self.enemies { e.future_strike = 0; }
            }
            ScriptOp::FatigueInc { val, aoe, aoe_check } => {
                let x = self.eval_val(val, ctx, owner, db).max(0);
                self.apply_enemy_debuff(ctx.target_enemy, *aoe, aoe_check.as_ref(), "fatigue", x, ctx.depth, db);
            }
            ScriptOp::CongealInc(ve) => {
                let x = self.eval_val(ve, ctx, owner, db).max(0);
                if let Some(t) = ctx.target_enemy {
                    if let Some(e) = self.enemies.get_mut(t) { e.congeal += x; }
                }
            }
            ScriptOp::AmplifyInc(ve) => {
                let x = self.eval_val(ve, ctx, owner, db).max(0);
                if let Some(t) = ctx.target_enemy {
                    if let Some(e) = self.enemies.get_mut(t) { e.amplify += x; }
                }
            }
            ScriptOp::TranquilizeInc(ve) => {
                let x = self.eval_val(ve, ctx, owner, db).max(0);
                if let Some(t) = ctx.target_enemy {
                    if let Some(e) = self.enemies.get_mut(t) { e.tranquilize += x; }
                }
            }
            ScriptOp::FortitudeBreak { aoe } => {
                if *aoe {
                    for e in &mut self.enemies { e.block = 0; }
                } else if let Some(t) = ctx.target_enemy {
                    if let Some(e) = self.enemies.get_mut(t) { e.block = 0; }
                }
            }
            ScriptOp::EvasiveDec(ve) => {
                let x = self.eval_val(ve, ctx, owner, db).max(0);
                if let Some(t) = ctx.target_enemy {
                    if let Some(e) = self.enemies.get_mut(t) { e.evasive = (e.evasive - x).max(0); }
                }
            }
            ScriptOp::TauntInc(ve) => {
                let x = self.eval_val(ve, ctx, owner, db).max(0);
                if let Some(t) = ctx.target_enemy {
                    if let Some(e) = self.enemies.get_mut(t) { e.taunt += x; }
                }
            }
            ScriptOp::DebuffReduceAll(ve) => {
                let x = self.eval_val(ve, ctx, owner, db).max(0);
                self.fatigue = (self.fatigue - x).max(0);
                self.fumble = (self.fumble - x).max(0);
                self.cripple = (self.cripple - x).max(0);
                self.poison = (self.poison - x).max(0);
                self.burning = (self.burning - x).max(0);
                self.vulnerable_player = (self.vulnerable_player - x).max(0);
                self.hex = (self.hex - x).max(0);
                self.stun = (self.stun - x).max(0);
                self.confuse = (self.confuse - x).max(0);
                self.fear = (self.fear - x).max(0);
                self.haunted = (self.haunted - x).max(0);
                if self.confuse == 0 {
                    self.buffs.retain(|b| b.id != "026");
                }
            }
            ScriptOp::FumbleInc(ve) => self.apply_player_debuff("fumble", self.eval_val(ve, ctx, owner, db).max(0), ctx.depth, db),
            ScriptOp::CrippleInc(ve) => self.apply_player_debuff("cripple", self.eval_val(ve, ctx, owner, db).max(0), ctx.depth, db),
            ScriptOp::PoisonInc(ve) => self.apply_player_debuff("poison", self.eval_val(ve, ctx, owner, db).max(0), ctx.depth, db),
            ScriptOp::BurningInc(ve) => self.apply_player_debuff("burning", self.eval_val(ve, ctx, owner, db).max(0), ctx.depth, db),
            ScriptOp::VulnPlayerInc(ve) => self.apply_player_debuff("vulnerable", self.eval_val(ve, ctx, owner, db).max(0), ctx.depth, db),
            ScriptOp::HexInc(ve) => self.apply_player_debuff("hex", self.eval_val(ve, ctx, owner, db).max(0), ctx.depth, db),
            ScriptOp::StunInc(ve) => self.apply_player_debuff("stun", self.eval_val(ve, ctx, owner, db).max(0), ctx.depth, db),
            ScriptOp::ConfuseInc(ve) => self.apply_player_debuff("confuse", self.eval_val(ve, ctx, owner, db).max(0), ctx.depth, db),

            // === Enlightened & Tempest ===
            ScriptOp::Chain { val, chain_type } => {
                let x = self.eval_val(val, ctx, owner, db).max(0);
                let new_ct = chain_type
                    .clone()
                    .or_else(|| ctx.card_type.map(|t| t.as_str().to_string()))
                    .unwrap_or_else(|| "ability".to_string());
                self.advance_chain(&new_ct, x, ctx.depth, db);
            }
            ScriptOp::ChainReset => {
                self.chain_count = 0;
                self.chain_type.clear();
            }
            ScriptOp::ZenEnter => {
                self.enter_zen(ctx.depth, db);
            }
            ScriptOp::ZenExit => {
                self.exit_zen(ctx.depth, db);
            }
            ScriptOp::ZenSet(b) => {
                if *b {
                    self.enter_zen(ctx.depth, db);
                } else {
                    self.exit_zen(ctx.depth, db);
                }
            }
            ScriptOp::ZealInc(ve) => {
                let x = self.eval_val(ve, ctx, owner, db).max(0);
                self.add_zeal(x, ctx.depth, db);
            }
            ScriptOp::ZealTrigger(ve) => {
                let thr = self.eval_val(ve, ctx, owner, db);
                if let Some(zi) = self.zeals.iter().position(|z| z.threshold == thr) {
                    self.trigger_zeal_slot(zi, ctx.depth, db);
                }
            }
            ScriptOp::ZealReset => {
                self.zeal = 0;
                for z in &mut self.zeals { z.triggered = false; }
            }
            ScriptOp::TempoPlus(ve) => {
                let x = self.eval_val(ve, ctx, owner, db).max(0);
                if x > 0 {
                    self.add_tempo_buff(x);
                    let mut hctx = ExecCtx { amount: x, depth: ctx.depth, ..Default::default() };
                    self.fire_hook("on_tempo", &mut hctx, db);
                }
            }
            ScriptOp::TempoMinus(ve) => {
                let x = self.eval_val(ve, ctx, owner, db).max(0);
                if x > 0 {
                    self.add_tempo_buff(-x);
                    let mut hctx = ExecCtx { amount: -x, depth: ctx.depth, ..Default::default() };
                    self.fire_hook("on_tempo", &mut hctx, db);
                }
            }
            ScriptOp::SpellCooldownSet(ve) => {
                let v = self.eval_val(ve, ctx, owner, db).max(0);
                for s in &mut self.spells {
                    s.cooldown = v;
                    s.ready = v == 0;
                }
            }
            ScriptOp::SpellCooldownLower(ve) => {
                let v = self.eval_val(ve, ctx, owner, db).max(0);
                for s in &mut self.spells {
                    s.cooldown = (s.cooldown - v).max(0);
                    if s.cooldown == 0 { s.ready = true; }
                }
            }
            ScriptOp::SpellValueSet(ve) => {
                let v = self.eval_val(ve, ctx, owner, db);
                for s in &mut self.spells { s.value = v; }
            }
            ScriptOp::SpellValueInc(ve) => {
                let v = self.eval_val(ve, ctx, owner, db);
                for s in &mut self.spells { s.value += v; }
            }
            ScriptOp::SpellValueDec(ve) => {
                let v = self.eval_val(ve, ctx, owner, db);
                for s in &mut self.spells { s.value = (s.value - v).max(0); }
            }
            ScriptOp::SpellCancel => ctx.cancel_spell = true,
            ScriptOp::TriggerIncrease(ve) => {
                ctx.extra_triggers += self.eval_val(ve, ctx, owner, db).max(0);
            }

            // === Weaver (Pets & Infest) ===
            ScriptOp::Weave { card_code, count } => {
                let n = self.eval_val(count, ctx, owner, db).clamp(1, MAX_PET_SLOTS as i32);
                for _ in 0..n {
                    self.weave_pet(card_code, 0, ctx.depth, db);
                }
            }
            ScriptOp::Unravel(ve) => {
                let n = self.eval_val(ve, ctx, owner, db).clamp(0, MAX_PET_SLOTS as i32) as usize;
                for _ in 0..n {
                    if let Some(pos) = self.pick_best_pet_to_unravel(db) {
                        self.unravel_pet_at(pos, ctx.target_enemy, ctx.depth, db);
                    }
                }
            }
            ScriptOp::UnravelSelf => {
                if let Some(slot) = ctx.pet_slot {
                    if let Some(pos) = self.pets.iter().position(|p| p.slot == slot) {
                        self.unravel_pet_at(pos, ctx.target_enemy, ctx.depth, db);
                    }
                }
            }
            ScriptOp::UnravelSlot(ve) => {
                let slot = self.eval_val(ve, ctx, owner, db).max(0) as usize;
                if let Some(pos) = self.pets.iter().position(|p| p.slot == slot) {
                    self.unravel_pet_at(pos, ctx.target_enemy, ctx.depth, db);
                }
            }
            ScriptOp::Foster(ve) => {
                let x = self.eval_val(ve, ctx, owner, db).max(0);
                for p in &mut self.pets {
                    p.ap += x;
                }
            }
            ScriptOp::PetApInc { val, scope, pet_target, others } => {
                let x = self.eval_val(val, ctx, owner, db);
                let mut affected_slots: Vec<usize> = Vec::new();
                match scope.as_str() {
                    "all" => {
                        for p in &mut self.pets {
                            if *others && ctx.pet_slot == Some(p.slot) {
                                continue;
                            }
                            p.ap = (p.ap + x).max(0);
                            affected_slots.push(p.slot);
                        }
                    }
                    "spread" => {
                        if !self.pets.is_empty() && x > 0 {
                            let len = self.pets.len();
                            for i in 0..x as usize {
                                self.pets[i % len].ap += 1;
                                let sl = self.pets[i % len].slot;
                                if !affected_slots.contains(&sl) {
                                    affected_slots.push(sl);
                                }
                            }
                        }
                    }
                    "hand_all" => {
                        for c in &mut self.hand {
                            if db.lookup_card(&c.code).map(|(d, _)| d.card_type == CardType::Pet).unwrap_or(false) {
                                c.pet_ap_buff += x;
                            }
                        }
                    }
                    _ => {
                        let resolved_slot = match pet_target.as_deref().map(|s| s.trim_start_matches('^')) {
                            Some("pet_highest_ap") => self.pets.iter().max_by_key(|p| p.ap).map(|p| p.slot),
                            Some("pet_effect") => ctx.effect_pet_slot.or(ctx.pet_slot),
                            Some("pet_passive") => ctx.pet_slot,
                            _ => ctx.effect_pet_slot.or(ctx.pet_slot).or_else(|| self.pets.iter().max_by_key(|p| p.ap).map(|p| p.slot)),
                        };
                        if let Some(slot) = resolved_slot {
                            if let Some(p) = self.pets.iter_mut().find(|p| p.slot == slot) {
                                p.ap = (p.ap + x).max(0);
                                if ctx.pet_slot == Some(slot) {
                                    ctx.pet_ap = p.ap;
                                }
                                affected_slots.push(slot);
                            }
                        }
                    }
                }
                if x > 0 {
                    for sl in affected_slots {
                        if let Some((code, ap, bap)) = self.pets.iter().find(|p| p.slot == sl).map(|p| (p.card_code.clone(), p.ap, p.base_ap)) {
                            let mut sctx = ExecCtx { amount: x, pet_slot: Some(sl), pet_ap: ap, pet_base_ap: bap, depth: ctx.depth, ..Default::default() };
                            if let Some((_, v)) = db.lookup_card(&code) {
                                self.exec_steps(v.hook("on_pet_ap_increase_self"), &mut sctx, &OwnerKind::Pet(sl), db);
                            }
                        }
                    }
                    let mut hctx = ExecCtx { amount: x, pet_slot: ctx.pet_slot, depth: ctx.depth, ..Default::default() };
                    self.fire_hook("on_pet_ap_increase", &mut hctx, db);
                    self.fire_hook("on_pet_ap_increase_post", &mut hctx, db);
                }
            }
            ScriptOp::PetApDec { val, scope, pet_target } => {
                let x = self.eval_val(val, ctx, owner, db).max(0);
                if scope == "all" {
                    for p in &mut self.pets { p.ap = (p.ap - x).max(0); }
                } else {
                    let resolved_slot = match pet_target.as_deref().map(|s| s.trim_start_matches('^')) {
                        Some("pet_highest_ap") => self.pets.iter().max_by_key(|p| p.ap).map(|p| p.slot),
                        Some("pet_effect") => ctx.effect_pet_slot.or(ctx.pet_slot),
                        _ => ctx.pet_slot,
                    };
                    if let Some(slot) = resolved_slot {
                        if let Some(p) = self.pets.iter_mut().find(|p| p.slot == slot) {
                            p.ap = (p.ap - x).max(0);
                            if ctx.pet_slot == Some(slot) {
                                ctx.pet_ap = p.ap;
                            }
                        }
                    }
                }
                if x > 0 {
                    let mut hctx = ExecCtx { amount: x, pet_slot: ctx.pet_slot, depth: ctx.depth, ..Default::default() };
                    self.fire_hook("on_pet_ap_decrease", &mut hctx, db);
                }
            }
            ScriptOp::PetApSet(ve) => {
                let x = self.eval_val(ve, ctx, owner, db).max(0);
                if let Some(slot) = ctx.pet_slot {
                    if let Some(p) = self.pets.iter_mut().find(|p| p.slot == slot) {
                        p.ap = x;
                        ctx.pet_ap = x;
                    }
                }
            }
            ScriptOp::PetActionInc { val, scope, pet_target } => {
                let x = self.eval_val(val, ctx, owner, db).max(0);
                if scope == "all" {
                    for p in &mut self.pets { p.actions_left += x; }
                } else {
                    let resolved_slot = match pet_target.as_deref().map(|s| s.trim_start_matches('^')) {
                        Some("pet_highest_ap") => self.pets.iter().max_by_key(|p| p.ap).map(|p| p.slot),
                        Some("pet_effect") => ctx.effect_pet_slot.or(ctx.pet_slot),
                        _ => ctx.pet_slot.or_else(|| self.pets.iter().max_by_key(|p| p.ap).map(|p| p.slot)),
                    };
                    if let Some(slot) = resolved_slot {
                        if let Some(p) = self.pets.iter_mut().find(|p| p.slot == slot) {
                            p.actions_left += x;
                        }
                    }
                }
            }
            ScriptOp::PetActionSet(ve) => {
                let x = self.eval_val(ve, ctx, owner, db).max(0);
                if let Some(slot) = ctx.pet_slot {
                    if let Some(p) = self.pets.iter_mut().find(|p| p.slot == slot) { p.actions_left = x; }
                }
            }
            ScriptOp::PetSelect { count, unravel, ap_inc, ap_dec, ap_reset, action_inc, weave_copies, add_copies, .. } => {
                let n = self.eval_val(count, ctx, owner, db).clamp(0, MAX_PET_SLOTS as i32) as usize;
                let inc_v = ap_inc.as_ref().map(|e| self.eval_val(e, ctx, owner, db)).unwrap_or(0);
                let dec_v = ap_dec.as_ref().map(|e| self.eval_val(e, ctx, owner, db)).unwrap_or(0);
                let act_v = action_inc.as_ref().map(|e| self.eval_val(e, ctx, owner, db)).unwrap_or(0);
                for _ in 0..n {
                    if self.pets.is_empty() { break; }
                    if *unravel {
                        if let Some(pos) = self.pick_best_pet_to_unravel(db) {
                            self.unravel_pet_at(pos, ctx.target_enemy, ctx.depth, db);
                        }
                    } else {
                        let best_pos = (0..self.pets.len()).max_by_key(|&i| self.pets[i].ap).unwrap();
                        if inc_v != 0 { self.pets[best_pos].ap = (self.pets[best_pos].ap + inc_v).max(0); }
                        if dec_v != 0 { self.pets[best_pos].ap = (self.pets[best_pos].ap - dec_v).max(0); }
                        if *ap_reset { self.pets[best_pos].ap = self.pets[best_pos].base_ap; }
                        if act_v != 0 { self.pets[best_pos].actions_left += act_v; }
                        let code = self.pets[best_pos].card_code.clone();
                        if *weave_copies {
                            self.weave_pet(&code, 0, ctx.depth, db);
                        }
                        if *add_copies {
                            self.add_card_to_hand_inner(code, true, false, false, ctx.depth, db);
                        }
                    }
                }
            }
            ScriptOp::Infest { countdown, key, aoe, trigger, effects } => {
                // Official rule: Infest countdown is DOUBLED on floor 2 and TRIPLED on floor 3!
                let base_cd = self.eval_val(countdown, ctx, owner, db).max(1);
                let cd = base_cd * self.floor.clamp(1, 3);
                let targets: Vec<usize> = if *aoe {
                    (0..self.enemies.len()).filter(|&i| self.enemies[i].hp > 0).collect()
                } else {
                    ctx.target_enemy.into_iter().collect()
                };
                for ti in targets {
                    if self.enemies[ti].hp > 0 {
                        self.enemies[ti].infests.push(SimInfest {
                            key: key.clone(),
                            countdown: cd,
                            value: base_cd,
                            counter: 0,
                            trigger_count: 1,
                            trigger: trigger.clone(),
                            effects: effects.clone(),
                        });
                        let mut ictx = ExecCtx { target_enemy: Some(ti), amount: cd, depth: ctx.depth, ..Default::default() };
                        self.fire_hook("on_infest_apply", &mut ictx, db);
                    }
                }
            }
            ScriptOp::InfestCountdownSet(ve) => {
                let cd = self.eval_val(ve, ctx, owner, db).max(1);
                if let Some(ti) = ctx.target_enemy {
                    if let Some(e) = self.enemies.get_mut(ti) {
                        for inf in &mut e.infests { inf.countdown = cd; }
                    }
                }
            }
            ScriptOp::InfestTriggerCountInc(ve) => {
                let inc = self.eval_val(ve, ctx, owner, db).max(0);
                if let Some(ti) = ctx.target_enemy {
                    if let Some(e) = self.enemies.get_mut(ti) {
                        for inf in &mut e.infests { inf.trigger_count += inc; }
                    }
                } else {
                    for e in &mut self.enemies {
                        for inf in &mut e.infests { inf.trigger_count += inc; }
                    }
                }
            }
            ScriptOp::InfestCopy | ScriptOp::InfestApplyCopy => {
                if let Some(ti) = ctx.target_enemy {
                    let cloned = self.enemies.get(ti).map(|e| e.infests.clone()).unwrap_or_default();
                    for j in 0..self.enemies.len() {
                        if j != ti && self.enemies[j].hp > 0 {
                            self.enemies[j].infests.extend(cloned.clone());
                        }
                    }
                }
            }
            // Value modifiers & misc no-ops inside action scripts
            ScriptOp::ModAdd { .. }
            | ScriptOp::ModSub { .. }
            | ScriptOp::ModMul { .. }
            | ScriptOp::ModDiv { .. }
            | ScriptOp::ModSet { .. }
            | ScriptOp::ModAtLeast(_)
            | ScriptOp::ModFloor
            | ScriptOp::Rewind
            | ScriptOp::Desync
            | ScriptOp::NoOp => {}
        }
    }

    fn apply_block(&mut self, raw_b: i32, from_card_play: bool, from_delay_block: bool, depth: u8, db: &GameDb) {
        let mut b = raw_b.max(0);
        // Enemy passive `sweltering_heat` caps block gained from cards!
        if from_card_play && self.has_enemy_passive("sweltering_heat") {
            let cap = self.enemy_passive_val("sweltering_heat").max(1);
            b = b.min(cap);
        }
        if b <= 0 {
            return;
        }
        let mut bctx = ExecCtx {
            amount: b,
            is_card_play: from_card_play,
            from_delay_block,
            depth,
            ..Default::default()
        };
        self.fire_hook("on_block", &mut bctx, db);
        let prev_threat = self.threat.max(0);
        self.threat = (prev_threat - b).max(0);
        let overflow = (b - prev_threat).max(0);
        bctx.overflow = overflow;
        self.fire_hook("on_block_post", &mut bctx, db);

        // Excess Block triggers enemy Congeal (Bleed), Amplify (Shock), and Tranquilize (Shii)!
        if overflow > 0 {
            for i in 0..self.enemies.len() {
                if self.enemies[i].hp <= 0 || self.is_enemy_immune(i) {
                    continue;
                }
                if self.enemies[i].congeal > 0 {
                    self.apply_enemy_debuff(Some(i), false, None, "bleed", overflow, depth, db);
                }
                if self.enemies[i].hp > 0 && self.enemies[i].amplify > 0 {
                    self.apply_enemy_debuff(Some(i), false, None, "shock", overflow, depth, db);
                }
                if self.enemies[i].hp > 0 && self.enemies[i].tranquilize > 0 {
                    self.apply_shii_to_enemy(i, overflow, false, depth, db);
                }
            }
        }
    }

    fn add_tempo_buff(&mut self, delta: i32) {
        if delta == 0 {
            return;
        }
        let (inc_id, dec_id, mut amt) = if delta > 0 {
            ("347", "357", delta)
        } else {
            ("357", "347", -delta)
        };
        if let Some(opp) = self.buffs.iter_mut().find(|b| b.id == dec_id) {
            let cancel = amt.min(opp.counter);
            opp.counter -= cancel;
            amt -= cancel;
            if opp.counter <= 0 {
                self.buffs.retain(|b| b.id != dec_id);
            }
        }
        if amt > 0 {
            if let Some(b) = self.buffs.iter_mut().find(|b| b.id == inc_id) {
                b.counter += amt;
            } else {
                self.buffs.push(SimBuff {
                    id: inc_id.to_string(),
                    counter: amt,
                    ready: true,
                    extra: String::new(),
                    extra_vals: Vec::new(),
                    extra_lists: Vec::new(),
                });
            }
        }
    }

    fn enter_zen(&mut self, depth: u8, db: &GameDb) {
        if !self.zen {
            self.zen = true;
            self.zen_cards_left = 5;
            if !self.has_buff("072") {
                self.buffs.push(SimBuff {
                    id: "072".to_string(),
                    counter: 5,
                    ready: true,
                    extra: String::new(),
                    extra_vals: Vec::new(),
                    extra_lists: Vec::new(),
                });
            }
            let mut hctx = ExecCtx { depth, ..Default::default() };
            self.fire_hook("on_zen_enter", &mut hctx, db);
        }
    }

    fn exit_zen(&mut self, depth: u8, db: &GameDb) {
        if self.zen {
            self.zen = false;
            self.zen_cards_left = 0;
            self.buffs.retain(|b| b.id != "072");
            let mut hctx = ExecCtx { depth, ..Default::default() };
            self.fire_hook("on_zen_exit", &mut hctx, db);
        }
    }

    fn advance_chain(&mut self, card_type_str: &str, amount: i32, depth: u8, db: &GameDb) {
        if amount <= 0 || self.zen {
            return;
        }
        if self.chain_type.is_empty() || self.chain_type == card_type_str {
            self.chain_type = card_type_str.to_string();
            self.chain_count += amount;
        } else {
            self.chain_type = card_type_str.to_string();
            self.chain_count = amount;
            let mut hctx = ExecCtx { depth, ..Default::default() };
            self.fire_hook("on_chain_break", &mut hctx, db);
        }
        if self.chain_count >= 3 && !self.zen {
            self.enter_zen(depth, db);
        }
    }

    fn add_zeal(&mut self, x: i32, depth: u8, db: &GameDb) {
        if x <= 0 {
            return;
        }
        let prev = self.zeal;
        self.zeal = (self.zeal + x).min(10);
        let mut zctx = ExecCtx { amount: x, from_zeal_increase: true, depth, ..Default::default() };
        self.fire_hook("on_zeal_increase_post", &mut zctx, db);
        let to_trigger: Vec<usize> = self
            .zeals
            .iter()
            .enumerate()
            .filter(|(_, z)| !z.triggered && z.threshold > prev && z.threshold <= self.zeal)
            .map(|(i, _)| i)
            .collect();
        for zi in to_trigger {
            self.trigger_zeal_slot(zi, depth, db);
        }
    }

    fn fire_script_enemy(&mut self, enemy_idx: usize, depth: u8, db: &GameDb) {
        if enemy_idx >= self.enemies.len() || self.enemies[enemy_idx].hp <= 0 {
            return;
        }
        let mut ectx = ExecCtx { target_enemy: Some(enemy_idx), depth, ..Default::default() };
        self.fire_hook("script_enemy", &mut ectx, db);
    }

    fn apply_player_debuff(&mut self, kind: &str, amt: i32, depth: u8, db: &GameDb) {
        if amt <= 0 { return; }
        match kind {
            "fumble" => self.fumble += amt,
            "cripple" => self.cripple += amt,
            "poison" => self.poison += amt,
            "burning" => self.burning += amt,
            "vulnerable" => self.vulnerable_player += amt,
            "hex" => self.hex += amt,
            "stun" => self.stun += amt,
            "confuse" => {
                self.confuse += amt;
                if let Some(b) = self.buffs.iter_mut().find(|b| b.id == "026") {
                    b.counter = self.confuse;
                }
            }
            "fear" => self.fear += amt,
            "haunted" => self.haunted += amt,
            _ => {}
        }
        let mut hctx = ExecCtx { amount: amt, depth, ..Default::default() };
        self.fire_hook("on_player_debuff", &mut hctx, db);
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_enemy_debuff(
        &mut self,
        target_idx: Option<usize>,
        aoe: bool,
        aoe_check: Option<&AoeCheck>,
        kind: &str,
        amt: i32,
        depth: u8,
        db: &GameDb,
    ) {
        if amt <= 0 { return; }
        let targets: Vec<usize> = if aoe {
            self.aoe_enemy_indices(aoe_check, target_idx)
        } else {
            target_idx.into_iter().collect()
        };
        for ti in targets {
            if self.enemies[ti].hp <= 0 || self.is_enemy_immune(ti) {
                continue;
            }
            if self.enemies[ti].blessed_shield > 0 {
                self.enemies[ti].blessed_shield -= 1;
                continue;
            }
            if kind == "weak" && self.enemies[ti].passive == "endless_suffering" {
                continue;
            }
            match kind {
                "weak" => self.enemies[ti].weak += amt,
                "vulnerable" => self.enemies[ti].vulnerable += amt,
                "slow" => self.enemies[ti].slow += amt,
                "bleed" => self.enemies[ti].bleed += amt,
                "shock" => self.enemies[ti].shock += amt,
                "fatigue" => self.enemies[ti].fatigue += amt,
                _ => {}
            }
            // Enemy passives reacting to debuffs
            if self.enemies[ti].passive == "without_number" && !self.enemies[ti].without_number_debuffed {
                self.enemies[ti].without_number_debuffed = true;
                self.enemies[ti].frenzy += 1;
            }
            if self.enemies[ti].passive == "shackled" && self.enemies[ti].shackled_ready {
                self.enemies[ti].shackled_ready = false;
                self.enemies[ti].ap += 1;
            }
            let mut hctx = ExecCtx { target_enemy: Some(ti), amount: amt, depth, ..Default::default() };
            self.fire_hook("on_enemy_debuff", &mut hctx, db);
            match kind {
                "weak" => self.fire_hook("on_weak_increase", &mut hctx, db),
                "vulnerable" => {
                    // Instability 011 (`One For All`): when an enemy becomes Vulnerable, player also suffers Vulnerable 1
                    if self.instab_one_for_all > 0 {
                        self.apply_player_debuff("vulnerable", 1, depth, db);
                    }
                    self.fire_hook("on_vulnerable_increase", &mut hctx, db);
                    self.fire_hook("on_vulnerable_increase_post", &mut hctx, db);
                }
                "slow" => self.fire_hook("on_slow_increase", &mut hctx, db),
                "bleed" => self.fire_hook("on_bleed_increase", &mut hctx, db),
                "shock" => self.fire_hook("on_shock_increase", &mut hctx, db),
                "fatigue" => self.fire_hook("on_fatigue_increase", &mut hctx, db),
                _ => {}
            }
            self.fire_script_enemy(ti, depth, db);
        }
    }

    fn trigger_zeal_slot(&mut self, zi: usize, depth: u8, db: &GameDb) {
        if zi >= self.zeals.len() { return; }
        let zid = self.zeals[zi].id.clone();
        self.zeals[zi].triggered = true;
        if let Some(zdef) = db.zeals.get(&zid) {
            let mut zctx = ExecCtx { zeal_triggering: true, depth, ..Default::default() };
            self.exec_steps(&zdef.zeal_trigger, &mut zctx, &OwnerKind::None, db);
            self.fire_hook("on_zeal_trigger", &mut zctx, db);
        }
    }

    fn weave_pet(&mut self, card_code: &str, ap_bonus: i32, depth: u8, db: &GameDb) {
        if self.pets.len() >= MAX_PET_SLOTS {
            let mut hctx = ExecCtx { depth, ..Default::default() };
            self.fire_hook("on_weave_fail", &mut hctx, db);
            return;
        }
        let used: Vec<usize> = self.pets.iter().map(|p| p.slot).collect();
        let slot = (0..MAX_PET_SLOTS).find(|s| !used.contains(s)).unwrap_or(self.pets.len());
        let p = parse_card_code(card_code);
        let (base_ap, sluggish, is_spider) = db
            .lookup_card(card_code)
            .map(|(d, v)| (v.pet_ap, v.sluggish, d.is_spider))
            .unwrap_or((2, false, false));
        let ap = (base_ap + ap_bonus).max(0);
        // Official rule: Sluggish pets do NOT gain an action when Woven!
        let init_actions = if sluggish { 0 } else { 1 };
        self.pets.push(SimPet {
            slot,
            card_code: card_code.to_string(),
            card_id: p.id,
            name: db.card_name(card_code),
            ap,
            base_ap,
            actions_left: init_actions,
            max_actions: 1,
            orig_xy: [360.0 + slot as f32 * 110.0, 620.0],
        });
        self.pets_woven_this_round += 1;
        let mut wctx = ExecCtx {
            pet_slot: Some(slot),
            pet_ap: ap,
            pet_base_ap: base_ap,
            card_code: Some(card_code.to_string()),
            card_spider: is_spider,
            depth,
            ..Default::default()
        };
        if let Some((_, v)) = db.lookup_card(card_code) {
            self.exec_steps(v.hook("on_weave_self"), &mut wctx, &OwnerKind::Pet(slot), db);
        }
        self.fire_hook("on_weave", &mut wctx, db);
    }

    fn unravel_pet_at(&mut self, pos: usize, target_enemy: Option<usize>, depth: u8, db: &GameDb) {
        if pos >= self.pets.len() { return; }
        let pet = self.pets.remove(pos);
        self.pets_unravelled_this_round += 1;
        // Official rule: Unravel removes the Pet from the board and sends it to the Discard pile!
        self.discard.push(pet.card_code.clone());
        let mut uctx = ExecCtx {
            target_enemy,
            pet_slot: Some(pet.slot),
            pet_ap: pet.ap,
            pet_base_ap: pet.base_ap,
            card_code: Some(pet.card_code.clone()),
            depth,
            ..Default::default()
        };
        if let Some((_, v)) = db.lookup_card(&pet.card_code) {
            self.exec_steps(v.hook("on_unravel_self"), &mut uctx, &OwnerKind::None, db);
        }
        self.fire_hook("on_unravel", &mut uctx, db);
    }

    fn pick_best_pet_to_unravel(&self, db: &GameDb) -> Option<usize> {
        if self.pets.is_empty() { return None; }
        (0..self.pets.len()).min_by_key(|&i| {
            let p = &self.pets[i];
            let has_unravel = db.lookup_card(&p.card_code).map(|(_, v)| !v.hook("on_unravel_self").is_empty()).unwrap_or(false);
            (if has_unravel { 0 } else { 1 }, p.actions_left, p.ap)
        })
    }

    fn matches_filter(&self, code: &str, foreseen: bool, f: &CardFilter, db: &GameDb) -> bool {
        let p = parse_card_code(code);
        let Some((def, var)) = db.lookup_card(code) else { return false };
        if !f.card_types.is_empty() && !f.card_types.contains(&def.card_type) { return false; }
        if let Some(b) = f.swift { if var.swift != b { return false; } }
        if let Some(b) = f.heavy { if var.heavy != b { return false; } }
        if let Some(b) = f.block { if def.is_block_card != b { return false; } }
        if let Some(b) = f.volatile { if var.volatile_card != b { return false; } }
        if let Some(b) = f.expel { if var.expel != b { return false; } }
        if let Some(b) = f.spider { if def.is_spider != b { return false; } }
        if let Some(b) = f.upgraded { if p.upgraded != b { return false; } }
        if let Some(b) = f.foreseen { if foreseen != b { return false; } }
        if let Some(b) = f.x_cost { if var.is_x_cost != b { return false; } }
        if let Some(e) = f.energy_eq { if var.energy != e { return false; } }
        // Inclusive semantics: `energy_more: X` means `>= X`, `energy_less: X` means `<= X`!
        if let Some(e) = f.energy_more { if var.energy < e { return false; } }
        if let Some(e) = f.energy_less { if var.energy > e { return false; } }
        if let Some(ref r) = f.rarity { if def.rarity != *r { return false; } }
        if let Some(b) = f.has_void_stone { if p.void_stone.is_some() != b { return false; } }
        true
    }

    fn card_intrinsic_value(&self, code: &str, db: &GameDb) -> f64 {
        let Some((def, var)) = db.lookup_card(code) else { return 2.0 };
        if matches!(def.card_type, CardType::Void | CardType::Affliction) {
            return -5.0;
        }
        let mut v = 5.0;
        if !var.hook("on_discard").is_empty() { v -= 4.0; }
        if var.swift { v += 3.0; }
        if var.energy == 0 { v += 2.5; }
        if var.is_x_cost { v += 3.0; }
        if def.rarity == "rare" { v += 3.5; }
        else if def.rarity == "uncommon" { v += 1.5; }
        if def.card_type == CardType::Pet { v += var.pet_ap as f64 * 0.6; }
        if parse_card_code(code).upgraded { v += 1.5; }
        v
    }

    fn pick_best_discard_index(&self, db: &GameDb) -> Option<usize> {
        if self.hand.is_empty() { return None; }
        (0..self.hand.len()).min_by(|&a, &b| {
            self.card_intrinsic_value(&self.hand[a].code, db)
                .partial_cmp(&self.card_intrinsic_value(&self.hand[b].code, db))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    }

    fn destroy_card_code(&mut self, code: String, depth: u8, db: &GameDb) {
        self.cards_destroyed += 1;
        let mut dctx = ExecCtx {
            card_code: Some(code.clone()),
            card_number_clean: parse_card_code(&code).id,
            depth,
            ..Default::default()
        };
        self.expel.push(code);
        self.fire_hook("on_card_destroy", &mut dctx, db);
    }

    fn discard_hand_card(&mut self, idx: usize, from_hand: bool, depth: u8, db: &GameDb) {
        if idx >= self.hand.len() { return; }
        let c = self.hand.remove(idx);
        self.discards_this_round += 1;
        let mut dctx = ExecCtx {
            card_code: Some(c.code.clone()),
            card_number_clean: c.id.clone(),
            duplicate_code: Some(c.code.clone()),
            discard_from_hand: from_hand,
            card_volatile: c.volatile_card,
            depth,
            ..Default::default()
        };
        if let Some((_, v)) = db.lookup_card(&c.code) {
            self.exec_steps(v.hook("on_discard"), &mut dctx, &OwnerKind::None, db);
        }
        if let Some(ref sid) = c.void_stone {
            if let Some(st) = db.void_stones.get(sid) {
                if !st.hook("on_discard").is_empty() {
                    if self.haunted > 0 {
                        self.haunted -= 1;
                    } else {
                        self.exec_steps(st.hook("on_discard"), &mut dctx, &OwnerKind::None, db);
                    }
                }
            }
        }
        self.fire_hook("on_card_discard", &mut dctx, db);
        if c.volatile_card {
            self.destroy_card_code(c.code, depth, db);
        } else {
            self.discard.push(c.code);
        }
    }

    fn add_card_to_hand_inner(&mut self, code: String, volatile: bool, expel: bool, upgraded: bool, depth: u8, db: &GameDb) {
        if self.hand.len() >= self.hand_limit { return; }
        let mut sc = SimCard::from_code(code, db);
        if volatile { sc.volatile_card = true; }
        if expel { sc.expel_override = true; }
        if upgraded { sc.upgraded = true; sc.code = format!("{}[1]", sc.id); }
        let code_for_hook = sc.code.clone();
        let clean_id = sc.id.clone();
        let ctype = db.lookup_card(&code_for_hook).map(|(d, _)| d.card_type);
        self.hand.push(sc);
        let hand_pos = self.hand.len() - 1;
        let mut hctx = ExecCtx {
            card_code: Some(code_for_hook),
            card_number_clean: clean_id,
            card_type: ctype,
            card_volatile: volatile,
            depth,
            ..Default::default()
        };
        self.fire_hook("on_card_add", &mut hctx, db);
        if let Some(rep_code) = hctx.replaced_code {
            if hand_pos < self.hand.len() {
                let mut rep = SimCard::from_code(rep_code, db);
                if volatile { rep.volatile_card = true; }
                self.hand[hand_pos] = rep;
            }
        }
    }

    /// Resolve a `card_add_void_stone` color/variable name into its `void_stones.json` ID.
    fn resolve_void_stone_id(stone: &str, ctx: &ExecCtx) -> Option<String> {
        let s = stone.trim().to_lowercase();
        match s.as_str() {
            "red" => Some("10".to_string()),
            "blue" => Some("11".to_string()),
            "green" => Some("12".to_string()),
            "yellow" => Some("13".to_string()),
            "purple" => Some("14".to_string()),
            "black" => Some("15".to_string()),
            "^effect_card_void_stone" | "effect_card_void_stone" => ctx.card_void_stone.clone(),
            "" | "none" | "0" => None,
            other => Some(other.to_string()),
        }
    }

    /// Socket `stone_id` onto an unstoned card code string (`NNN[u]` -> `NNN[u]{stone_id}`).
    pub(crate) fn socket_void_stone_on_code(code: &str, stone_id: &str) -> Option<String> {
        let p = parse_card_code(code);
        if p.void_stone.is_some() || stone_id.is_empty() {
            return None;
        }
        let prefix = if p.is_ghost && p.is_void_generated {
            "vg"
        } else if p.is_void_generated {
            "v"
        } else if p.is_ghost {
            "g"
        } else {
            ""
        };
        let up = if p.upgraded { 1 } else { 0 };
        Some(format!("{prefix}{}[{up}]{stone_id}", p.id))
    }

    /// Fire `on_player_death` (e.g. Adopted Puppy `397`, In Emergency Break Glass `512`) when player HP drops <= 0!
    fn try_player_death_save(&mut self, depth: u8, db: &GameDb) {
        if self.hp > 0 {
            return;
        }
        let has_save = self.artifacts.iter().any(|a| {
            db.items
                .get(&a.id)
                .map(|d| d.hooks.contains_key("on_player_death"))
                .unwrap_or(false)
        }) || self.buffs.iter().any(|b| {
            db.buffs
                .get(&b.id)
                .map(|d| d.hooks.contains_key("on_player_death"))
                .unwrap_or(false)
        });
        if !has_save {
            return;
        }
        self.hp = 0;
        let mut dctx = ExecCtx { depth, ..Default::default() };
        self.fire_hook("on_player_death", &mut dctx, db);
        if self.hp > 0 {
            self.death_save_used = true;
        }
    }

    /// Spawn a battle minion/ally (e.g. Phobos Carcinization, Bruce Encircle) and fire `on_enemy_spawn`
    /// on all active items (9) and buffs (6)!
    fn spawn_enemy(&mut self, enemy_id: &str, hp_scale: f64, depth: u8, db: &GameDb) -> Option<usize> {
        if self.alive_enemies_count() >= 3 {
            return None;
        }
        let def = db.enemies.get(enemy_id)?;
        let scaled_hp = ((def.base_hp as f64) * hp_scale.max(0.1) - 1e-9).ceil().max(1.0) as i32;
        let passive = def.passive.clone();
        let passive_val = db
            .enemy_abilities
            .get(&passive)
            .map(|ab| ab.value_for_tier(self.floor.saturating_sub(1) as usize))
            .unwrap_or(0);
        let new_idx = self.enemies.len();
        self.enemies.push(SimEnemy {
            enemy_id: def.id.clone(),
            name: def.id.clone(),
            hp: scaled_hp,
            max_hp: scaled_hp,
            block: 0,
            ap: def.ap,
            frenzy: def.frenzy.max(1),
            weak: 0,
            vulnerable: 0,
            slow: 0,
            bleed: 0,
            shii: 0,
            shock: 0,
            future_strike: 0,
            fatigue: 0,
            congeal: 0,
            amplify: 0,
            tranquilize: 0,
            evasive: 0,
            taunt: 0,
            immune: false,
            minion: def.enemy_type == "minion",
            blessed_shield: if passive == "blessed_plating" { 1 } else { 0 },
            p_shift: 0,
            blood_retrieval_triggered: false,
            passive: passive.clone(),
            passive_val,
            passive_counter: 0,
            ability_queued: String::new(),
            intent_type: "attack".to_string(),
            intent_dmg: def.ap * def.frenzy.max(1),
            quick_anger_ready: passive == "quick_to_anger",
            shackled_ready: passive == "shackled",
            without_number_debuffed: false,
            dmg_taken_this_turn: 0,
            attacks_taken_this_turn: 0,
            infests: Vec::new(),
            enemy_vals: Vec::new(),
            orig_idx: new_idx,
            orig_xy: [0.0, 0.0],
        });
        let mut sctx = ExecCtx {
            target_enemy: Some(new_idx),
            depth: depth + 1,
            ..Default::default()
        };
        self.fire_hook("on_enemy_spawn", &mut sctx, db);
        Some(new_idx)
    }

    /// Exact GameMaker `GameState_Shuffling` + `RigAndShuffle`:
    /// reseed via `Seed_Set_Battle` (when seed known), split rigged vs unrigged BEFORE shuffling,
    /// shuffle each list with WELL512a `array_shuffle_ext`, then place rigged on top of deck!
    fn reshuffle_discard(&mut self, db: &GameDb) {
        if self.discard.is_empty() {
            return;
        }
        // Instability 022 (`What Comes Around`): first reshuffle of combat shuffles in 1/2/3 Banes!
        if self.instab_what_comes_around > 0 && !self.what_comes_around_done {
            self.what_comes_around_done = true;
            for _ in 0..self.instab_what_comes_around.clamp(1, 3) {
                self.discard.push("951[0]".to_string());
            }
        }
        let mut hctx = ExecCtx::default();
        self.fire_hook("on_shuffling", &mut hctx, db);
        // Enemy passive `growth`: +AP each reshuffle
        for e in &mut self.enemies {
            if e.hp > 0 && e.passive == "growth" {
                e.ap += e.passive_val.max(1);
            }
        }
        if self.has_battle_seed {
            self.rng = Well512::from_battle_seed(self.run_seed, self.room_seedbump, self.round, 0);
        }
        let mut pool = std::mem::take(&mut self.discard);
        self.rng.rig_and_shuffle(&mut pool, |code| {
            let p = parse_card_code(code);
            db.lookup_card(code).map(|(_, v)| v.rigged).unwrap_or(false)
                || p.void_stone
                    .as_ref()
                    .and_then(|sid| db.void_stones.get(sid))
                    .map(|st| st.rigged)
                    .unwrap_or(false)
        });
        let added = pool.len();
        self.deck.extend(pool);
        self.foreseen_deck.extend(std::iter::repeat(false).take(added));
    }

    fn draw_cards(&mut self, count: i32, db: &GameDb) {
        for _ in 0..count.max(0) {
            if self.hand.len() >= self.hand_limit {
                break;
            }
            if self.deck.is_empty() {
                self.reshuffle_discard(db);
            }
            if self.deck.is_empty() {
                break;
            }
            let code = self.deck.remove(0);
            let mut foreseen = if !self.foreseen_deck.is_empty() { self.foreseen_deck.remove(0) } else { false };
            let is_aff = db.lookup_card(&code).map(|(d, _)| matches!(d.card_type, CardType::Affliction | CardType::Void)).unwrap_or(false);

            // Official Fumble rule: next X non-affliction cards drawn go to discard and are replaced with Volatile copies!
            let mut sc = SimCard::from_code(code.clone(), db);
            if self.fumble > 0 && !is_aff {
                self.fumble -= 1;
                self.discard.push(code.clone());
                sc.volatile_card = true;
                sc.foreseen = false;
                foreseen = false;
            } else {
                sc.foreseen = foreseen;
            }
            self.hand.push(sc);
            self.draws_this_round += 1;

            // Card `on_draw` hook + global `on_card_draw`
            let mut dctx = ExecCtx {
                card_code: Some(code.clone()),
                card_number_clean: parse_card_code(&code).id,
                card_foreseen: foreseen,
                ..Default::default()
            };
            if let Some((_, v)) = db.lookup_card(&code) {
                self.exec_steps(v.hook("on_draw"), &mut dctx, &OwnerKind::None, db);
            }
            self.fire_hook("on_card_draw", &mut dctx, db);

            // Enemy passives reacting to card draws!
            for e in &mut self.enemies {
                if e.hp <= 0 { continue; }
                match e.passive.as_str() {
                    "in_time_i_grow" => {
                        e.passive_counter += 1;
                        if e.passive_counter >= 6 {
                            e.passive_counter = 0;
                            e.ap += 1;
                        }
                    }
                    "my_loyal_following" if !is_aff => {
                        self.threat += e.passive_val.max(1);
                    }
                    "swamp_witch" if is_aff => e.frenzy += 1,
                    "prey_on_the_weak" | "a_well_timed_curse" | "infestation" if is_aff => {
                        e.ap += e.passive_val.max(1);
                    }
                    "chill_of_death" if is_aff => e.ap += 4,
                    _ => {}
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn deal_damage_to_enemy(
        &mut self,
        idx: usize,
        base: i32,
        with_rage: bool,
        is_attack: bool,
        _with_fatigue: bool,
        bypass_immune: bool,
        ctx: &mut ExecCtx,
        db: &GameDb,
    ) {
        if idx >= self.enemies.len() || self.enemies[idx].hp <= 0 || base <= 0 {
            return;
        }
        if !bypass_immune && self.is_enemy_immune(idx) {
            return;
        }
        // Enemy passive `blessed_plating` (`blessed_shield`) ignores first instance(s) of damage or debuff!
        if self.enemies[idx].blessed_shield > 0 {
            self.enemies[idx].blessed_shield -= 1;
            return;
        }

        // Enemy passives triggered when targeted by an attack
        if is_attack {
            self.enemies[idx].attacks_taken_this_turn += 1;
            if self.enemies[idx].taunt > 0 {
                self.enemies[idx].taunt -= 1;
            }
            match self.enemies[idx].passive.as_str() {
                "ignite" => self.threat += self.enemies[idx].passive_val.max(2),
                "the_need_to_survive" => self.enemies[idx].frenzy += 1,
                "endless_swarm" => self.enemies[idx].frenzy = (self.enemies[idx].frenzy - 1).max(1),
                "under_his_eye" => {
                    let h = self.enemies[idx].passive_val.max(2);
                    self.enemies[idx].hp = (self.enemies[idx].hp + h).min(self.enemies[idx].max_hp);
                }
                _ => {}
            }
        }

        let mut dmg = base;
        let mut shock_trig = false;
        if is_attack && self.enemies[idx].shock > 0 {
            let sh = self.enemies[idx].shock;
            dmg += sh;
            self.enemies[idx].shock /= 2;
            shock_trig = true;
            let mut sctx = ExecCtx { target_enemy: Some(idx), amount: sh, shock_triggered: true, depth: ctx.depth, ..Default::default() };
            self.fire_hook("on_shock_decrease", &mut sctx, db);
        }
        // Official VoV YYC formula: Rage and Vulnerable BOTH round UP via `ceil()`!
        if with_rage && self.rage != 0 {
            let eff_rage = if self.has_enemy_passive("gloom") { self.rage.min(25) } else { self.rage };
            dmg = ((dmg as f64) * ((100 + eff_rage).max(0) as f64) / 100.0 - 1e-9).ceil() as i32;
        }
        if self.enemies[idx].vulnerable > 0 {
            dmg = ((dmg as f64) * 1.5 - 1e-9).ceil() as i32;
        }
        let dmg = dmg.max(0);
        let blk = self.enemies[idx].block.min(dmg);
        self.enemies[idx].block -= blk;
        let raw_hp_dmg = dmg - blk;
        let hp_dmg = raw_hp_dmg.min(self.enemies[idx].hp);
        let overflow = (raw_hp_dmg - hp_dmg).max(0);
        self.enemies[idx].hp -= hp_dmg;
        self.enemies[idx].dmg_taken_this_turn += hp_dmg;
        self.dmg_dealt_total += hp_dmg;

        // Tick Infest countdowns on enemy!
        if hp_dmg > 0 && !self.enemies[idx].infests.is_empty() {
            let mut triggered_infests = Vec::new();
            let mut remaining = Vec::new();
            for mut inf in std::mem::take(&mut self.enemies[idx].infests) {
                inf.countdown -= hp_dmg;
                if inf.countdown <= 0 {
                    triggered_infests.push(inf);
                } else {
                    remaining.push(inf);
                }
            }
            self.enemies[idx].infests = remaining;
            for inf in triggered_infests {
                self.trigger_infest(idx, &inf, ctx.depth, db);
            }
        }

        // Enemy passives reacting to damage taken
        if hp_dmg > 0 && self.enemies[idx].passive == "loose_backpack" {
            self.essence_gained += hp_dmg * self.enemies[idx].passive_val.max(1);
        }
        if hp_dmg > 0 && self.enemies[idx].hp > 0 {
            match self.enemies[idx].passive.as_str() {
                "hit_me_again" => {
                    self.enemies[idx].passive_counter += hp_dmg;
                    while self.enemies[idx].passive_counter >= 25 {
                        self.enemies[idx].passive_counter -= 25;
                        self.enemies[idx].frenzy += 1;
                    }
                }
                "quick_to_anger" if self.enemies[idx].quick_anger_ready => {
                    self.enemies[idx].quick_anger_ready = false;
                    self.enemies[idx].frenzy += 1;
                }
                "blood_retrieval" if !self.enemies[idx].blood_retrieval_triggered && self.enemies[idx].dmg_taken_this_turn >= 50 => {
                    self.enemies[idx].blood_retrieval_triggered = true;
                    let bonus = self.enemies[idx].max_hp / 2;
                    self.enemies[idx].max_hp += bonus;
                    self.enemies[idx].hp += bonus;
                }
                _ => {}
            }
        }

        let mut dctx = ExecCtx {
            target_enemy: Some(idx),
            amount: hp_dmg,
            overflow,
            shock_triggered: shock_trig,
            is_attack,
            from_echo_wall: ctx.from_echo_wall,
            depth: ctx.depth,
            ..Default::default()
        };
        self.fire_hook("on_damage_enemy", &mut dctx, db);
        self.fire_hook("on_damage_enemy_post", &mut dctx, db);

        if self.enemies[idx].hp <= 0 {
            self.on_enemy_killed(idx, ctx, db);
        } else {
            self.fire_script_enemy(idx, ctx.depth, db);
        }
        self.check_shii_kills(ctx.depth, db);
    }

    fn deal_direct_hp_damage_to_enemy(&mut self, idx: usize, dmg: i32, depth: u8, db: &GameDb) {
        if idx >= self.enemies.len() || self.enemies[idx].hp <= 0 || dmg <= 0 { return; }
        let hp_d = dmg.min(self.enemies[idx].hp);
        self.enemies[idx].hp -= hp_d;
        self.dmg_dealt_total += hp_d;
        if self.enemies[idx].hp <= 0 {
            let mut kctx = ExecCtx { depth, ..Default::default() };
            self.on_enemy_killed(idx, &mut kctx, db);
        } else {
            self.fire_script_enemy(idx, depth, db);
        }
        self.check_shii_kills(depth, db);
    }

    fn trigger_infest(&mut self, enemy_idx: usize, inf: &SimInfest, depth: u8, db: &GameDb) {
        for _ in 0..inf.trigger_count.clamp(1, 8) {
            let mut ictx = ExecCtx {
                target_enemy: Some(enemy_idx),
                amount: inf.value,
                local_counter: inf.counter,
                depth,
                ..Default::default()
            };
            if !inf.trigger.is_empty() {
                self.exec_steps(&inf.trigger, &mut ictx, &OwnerKind::None, db);
            } else {
                match inf.key.as_str() {
                    "block" => self.apply_block(inf.value / 2, false, false, depth, db),
                    "damage" => self.deal_direct_hp_damage_to_enemy(enemy_idx, inf.value, depth, db),
                    _ => {}
                }
            }
            self.fire_hook("on_infest_trigger", &mut ictx, db);
        }
    }

    fn on_enemy_killed(&mut self, idx: usize, ctx: &mut ExecCtx, db: &GameDb) {
        let passive = self.enemies[idx].passive.clone();
        let pval = self.enemies[idx].passive_val;
        let max_hp = self.enemies[idx].max_hp;
        let ename_low = self.enemies[idx].name.to_lowercase();

        // Trigger remaining Infests on death!
        let remaining_infests = std::mem::take(&mut self.enemies[idx].infests);
        for inf in remaining_infests {
            self.trigger_infest(idx, &inf, ctx.depth, db);
        }

        // Card `on_slay` hook if killed during card play!
        if let Some(ref cc) = ctx.card_code.clone() {
            if let Some((_, v)) = db.lookup_card(cc) {
                self.exec_steps(v.hook("on_slay"), ctx, &OwnerKind::None, db);
            }
        }

        // Dead enemy's own death passive
        match passive.as_str() {
            "bloated" => self.threat += pval.max(8),
            "leader" => {
                for j in 0..self.enemies.len() {
                    if j != idx && self.enemies[j].hp > 0 { self.enemies[j].weak += 3; }
                }
            }
            "from_dust" => {
                let h = pval.max(4);
                for j in 0..self.enemies.len() {
                    if j != idx && self.enemies[j].hp > 0 && self.enemies[j].name.to_lowercase().contains("king") {
                        self.enemies[j].hp = (self.enemies[j].hp + h).min(self.enemies[j].max_hp);
                    }
                }
            }
            "just_a_flesh_wound" => {
                let dmg = max_hp / 2;
                for j in 0..self.enemies.len() {
                    if j != idx && self.enemies[j].hp > 0 && self.enemies[j].name.to_lowercase().contains("arkaos") {
                        let d = dmg.min(self.enemies[j].hp);
                        self.enemies[j].hp -= d;
                        self.dmg_dealt_total += d;
                    }
                }
            }
            "drawn_to_the_flame" => self.burning /= 2,
            "caught" => self.poison /= 2,
            "armour_plating" => self.apply_player_debuff("confuse", 1, ctx.depth, db),
            "quarantine" => {
                for _ in 0..pval.max(2) {
                    self.add_card_to_hand_inner("951[0]".to_string(), false, false, false, ctx.depth, db);
                }
            }
            "kaboom" => {
                self.burning += pval.max(6);
                self.discard.push("951[0]".to_string());
            }
            "shackled" => {
                self.energy = (self.energy + 1).min(self.compute_max_energy(db));
            }
            "blessing_of_dawn" => {
                for j in 0..self.enemies.len() {
                    if j != idx && self.enemies[j].hp > 0 { self.enemies[j].ap += 1; }
                }
            }
            "ashes_to_ashes" => {
                let h = max_hp / 5;
                for j in 0..self.enemies.len() {
                    if j != idx && self.enemies[j].hp > 0 {
                        self.enemies[j].hp = (self.enemies[j].hp + h).min(self.enemies[j].max_hp);
                    }
                }
            }
            "you_dare_kill_the_king?" => {
                for _ in 0..5 { self.discard.push("951[0]".to_string()); }
            }
            _ => {}
        }

        // Surviving allies' passives reacting to an ally dying
        for j in 0..self.enemies.len() {
            if j == idx || self.enemies[j].hp <= 0 { continue; }
            match self.enemies[j].passive.as_str() {
                "the_need_to_survive" | "without_number" => self.enemies[j].frenzy += 1,
                "quick_to_anger" if self.enemies[j].quick_anger_ready => {
                    self.enemies[j].quick_anger_ready = false;
                    self.enemies[j].frenzy += 1;
                }
                "blood_soaked" => self.enemies[j].ap += self.enemies[j].passive_val.max(2),
                "blood_vendetta" => self.enemies[j].ap += self.enemies[j].passive_val.max(2),
                "my_creations!" if ename_low.contains("creation") => {
                    self.enemies[j].frenzy += self.enemies[j].passive_val.max(1);
                }
                "spare_parts" if ename_low.contains("taxidermist") => self.enemies[j].frenzy += 1,
                _ => {}
            }
        }

        let mut dctx = ExecCtx { target_enemy: Some(idx), depth: ctx.depth, ..Default::default() };
        self.fire_hook("on_enemy_death", &mut dctx, db);
    }

    fn apply_shii_to_enemy(&mut self, idx: usize, base: i32, is_attack: bool, depth: u8, db: &GameDb) {
        if idx >= self.enemies.len() || self.enemies[idx].hp <= 0 || base <= 0 || self.is_enemy_immune(idx) {
            return;
        }
        // Official Fatigue rule: adds target's Fatigue to Shii applied!
        let mut val = base + self.enemies[idx].fatigue.max(0);
        if is_attack && self.rage != 0 {
            let eff_rage = if self.has_enemy_passive("gloom") { self.rage.min(25) } else { self.rage };
            val = ((val as f64) * ((100 + eff_rage).max(0) as f64) / 100.0 - 1e-9).ceil() as i32;
        }
        let val = val.max(0);
        self.enemies[idx].shii += val;
        let mut sctx = ExecCtx { target_enemy: Some(idx), amount: val, depth, ..Default::default() };
        self.fire_hook("on_shii", &mut sctx, db);
        self.fire_script_enemy(idx, depth, db);
        self.check_shii_kills(depth, db);
    }

    fn check_shii_kills(&mut self, depth: u8, db: &GameDb) {
        loop {
            let killed = self.enemies.iter().position(|e| e.hp > 0 && e.shii > e.hp);
            let Some(k) = killed else { break };
            let overflow = self.enemies[k].shii / 2;
            self.dmg_dealt_total += self.enemies[k].hp;
            self.enemies[k].hp = 0;
            self.enemies[k].shii = 0;
            let mut kctx = ExecCtx { depth, ..Default::default() };
            self.on_enemy_killed(k, &mut kctx, db);
            let alive: Vec<usize> = self
                .enemies
                .iter()
                .enumerate()
                .filter(|(_, e)| e.hp > 0)
                .map(|(i, _)| i)
                .collect();
            if !alive.is_empty() && overflow > 0 {
                let share = (overflow / alive.len() as i32).max(1);
                for ai in alive {
                    self.enemies[ai].shii += share;
                }
            }
        }
    }

    fn play_card(&mut self, hand_pos: usize, target_idx: Option<usize>, db: &GameDb) -> bool {
        if hand_pos >= self.hand.len() {
            return false;
        }
        let card = self.hand[hand_pos].clone();
        let Some((def, var)) = db.lookup_card(&card.code) else {
            return false;
        };
        if card.unplayable || var.unplayable {
            return false;
        }

        // Official Hex rule: next card played is sent to Discard (or destroyed if Volatile) without playing!
        if self.hex > 0 {
            self.hex -= 1;
            self.hand.remove(hand_pos);
            if card.volatile_card {
                self.destroy_card_code(card.code, 0, db);
            } else {
                self.discard.push(card.code);
            }
            return true;
        }

        let cost = self.card_energy(&card, db);
        if self.energy < cost {
            return false;
        }
        let raw_x_spent = if var.is_x_cost { self.energy } else { 0 };
        self.energy -= cost;
        self.hand.remove(hand_pos);

        self.cards_this_round += 1;
        self.cards_played_total += 1;
        let is_attack = matches!(def.card_type, CardType::Attack | CardType::Affliction);
        match def.card_type {
            CardType::Attack => self.attacks_played += 1,
            CardType::Ability => self.abilities_played += 1,
            CardType::Buff => self.buffs_played += 1,
            CardType::Pet => self.pets_played += 1,
            _ => {}
        }

        // Enemy passives reacting to playing a card
        for e in &mut self.enemies {
            if e.hp <= 0 { continue; }
            match e.passive.as_str() {
                "swamp_witch" if def.card_type == CardType::Attack => self.threat += e.passive_val.max(2),
                "chill_of_death" if def.is_block_card => {
                    for _ in 0..e.passive_val.max(1) { self.discard.push("951[0]".to_string()); }
                }
                "absorb" => {
                    e.passive_counter += 1;
                    if e.passive_counter >= 4 {
                        e.passive_counter = 0;
                        e.ap += e.passive_val.max(1);
                    }
                }
                "cursed_clover" => {
                    e.passive_counter += 1;
                    if e.passive_counter >= 4 {
                        e.passive_counter = 0;
                        if self.poison > 0 { self.burning += 3; }
                        self.poison += 2;
                    }
                }
                "fight_me_fair" if var.energy == 0 && !var.is_x_cost => e.frenzy += 1,
                "short_fuse" => {
                    if e.passive_counter > 0 {
                        e.passive_counter -= 1;
                        if e.passive_counter == 0 {
                            self.threat += e.passive_val.max(6);
                        }
                    }
                }
                "infernal_trickster" => self.poison = (self.poison - cost).max(0),
                // Phobos minions (`aichmophobia`, `nyctophobia`, `basophobia`, `megalophobia`) trigger in
                // `GameState_EnemyPrePassive` when Phobos attacks with >= 2 minions, handled in `end_turn_and_advance`.
                "aichmophobia" | "nyctophobia" | "basophobia" | "megalophobia" => {}
                _ => {}
            }
        }

        let mut ctx = ExecCtx {
            target_enemy: target_idx,
            is_attack,
            is_card_play: true,
            card_code: Some(card.code.clone()),
            card_number_clean: card.id.clone(),
            card_energy: cost,
            card_base_energy: var.energy,
            card_is_x_cost: var.is_x_cost,
            x_cost: raw_x_spent,
            card_type: Some(def.card_type),
            card_swift: var.swift,
            card_heavy: var.heavy,
            card_block: def.is_block_card,
            card_volatile: card.volatile_card,
            card_expel: card.expel_override || var.expel,
            card_spider: def.is_spider,
            card_upgraded: card.upgraded,
            card_foreseen: card.foreseen,
            card_balanced: var.balanced,
            card_can_rebound: var.rebound && !card.rebounded_this_turn,
            card_has_void_stone: card.void_stone.is_some(),
            card_void_stone: card.void_stone.clone(),
            card_rarity: def.rarity.clone(),
            card_target: def.target,
            stored_value: card.stored_value,
            pet_ap: var.pet_ap + card.pet_ap_buff,
            pet_base_ap: var.pet_ap,
            ..Default::default()
        };

        // Apply `script_xcost` modifiers (e.g., Halberd item `455` adds +3 to X-cost!)
        if var.is_x_cost {
            ctx.x_cost = self.apply_value_modifier_hook("script_xcost", raw_x_spent, &ctx, db).max(0);
        }

        // Fire `on_energy_decrease` / `on_energy_decrease_post` (consumes Tempo buffs `347`/`357`, tracks spent energy!)
        {
            let mut ectx = ExecCtx {
                is_card_play: true,
                card_code: Some(card.code.clone()),
                card_number_clean: card.id.clone(),
                card_energy: cost,
                card_base_energy: var.energy,
                card_is_x_cost: var.is_x_cost,
                card_type: Some(def.card_type),
                amount: cost,
                ..Default::default()
            };
            self.fire_hook("on_energy_decrease", &mut ectx, db);
            self.fire_hook("on_energy_decrease_post", &mut ectx, db);
        }

        // Tempest automatic Zeal gain: +1 Zeal per Energy spent playing cards!
        if self.player_class == "tempest" && cost > 0 {
            self.add_zeal(cost, ctx.depth, db);
        }

        // Pre-play hooks (buffs/artifacts + void stone + card)
        self.fire_hook("on_card_pre_play", &mut ctx, db);
        if let Some(ref sid) = card.void_stone {
            if let Some(st) = db.void_stones.get(sid) {
                if !st.hook("on_pre_play").is_empty() {
                    if self.haunted > 0 {
                        self.haunted -= 1;
                    } else {
                        self.exec_steps(st.hook("on_pre_play"), &mut ctx, &OwnerKind::None, db);
                    }
                }
            }
        }
        self.exec_steps(var.hook("on_pre_play"), &mut ctx, &OwnerKind::None, db);

        // Official Death Strike rule: on Attack play, spend `cost.max(1)` Death Strike for `Trigger +1`!
        if def.card_type == CardType::Attack {
            let ds_cost = cost.max(1);
            if self.death_strike >= ds_cost {
                self.death_strike -= ds_cost;
                ctx.extra_triggers += 1;
                let mut dsctx = ExecCtx { amount: ds_cost, depth: ctx.depth, ..Default::default() };
                self.fire_hook("on_death_strike_spend", &mut dsctx, db);
            }
        }

        // If this is a Pet card, weave it onto the board!
        if def.card_type == CardType::Pet {
            self.weave_pet(&card.code, card.pet_ap_buff, ctx.depth, db);
        }

        // Swift triggers 1 + combo (+ any trigger_increase from pre-play/Death Strike!),
        // resetting combo UNLESS card is Balanced!
        let base_triggers = if var.swift {
            let t = 1 + self.combo.max(0);
            if self.combo > 0 && !var.balanced {
                let dec = self.combo;
                self.combo = 0;
                let mut cctx = ExecCtx { amount: dec, depth: ctx.depth, ..Default::default() };
                self.fire_hook("on_combo_decrease_post", &mut cctx, db);
            }
            t
        } else {
            1
        };
        let total_triggers = (base_triggers + ctx.extra_triggers).clamp(1, 12);

        let mut card_after = card.clone();
        card_after.foreseen = false; // Foresight lasts only until the card is played!
        let was_zen = self.zen;

        // Execute card `on_play` + Void Stone `on_play` for EVERY trigger (respecting `inert` & `haunted`)!
        for _ in 0..total_triggers {
            self.exec_steps(var.hook("on_play"), &mut ctx, &OwnerKind::None, db);
            if let Some(ref sid) = card_after.void_stone.clone() {
                if let Some(stone) = db.void_stones.get(sid) {
                    let stone_inert = stone.inert || var.inert || card_after.inert_active;
                    if !stone_inert || !card_after.stone_used_this_turn {
                        if self.haunted > 0 {
                            self.haunted -= 1;
                        } else {
                            self.exec_steps(stone.hook("on_play"), &mut ctx, &OwnerKind::None, db);
                            self.fire_hook("script_void_stone", &mut ctx, db);
                            if stone_inert {
                                card_after.stone_used_this_turn = true;
                            }
                        }
                    }
                }
            }
        }
        self.exec_steps(var.hook("on_post_play"), &mut ctx, &OwnerKind::None, db);

        // Enlightened automatic Chain & Zen tracking (skipped for `Desync` cards)!
        if self.player_class == "enlightened" && !var.desync {
            if was_zen {
                if self.zen {
                    self.zen_cards_left -= 1;
                    if let Some(zb) = self.buffs.iter_mut().find(|b| b.id == "072") {
                        zb.counter = self.zen_cards_left.max(0);
                    }
                    if self.zen_cards_left <= 0 {
                        self.exit_zen(ctx.depth, db);
                    }
                }
            } else if matches!(def.card_type, CardType::Attack | CardType::Ability | CardType::Buff | CardType::Affliction) {
                self.advance_chain(def.card_type.as_str(), 1, ctx.depth, db);
            }
        }

        // Global post-play hooks (buffs, artifacts, pets, infests)
        self.fire_hook("on_card_post_play", &mut ctx, db);

        // Destination resolution (`Set Up` overrides even Expel / Destroy!)
        if self.set_up > 0 {
            self.set_up -= 1;
            self.deck.insert(0, card_after.code);
            self.foreseen_deck.insert(0, false);
            return true;
        }

        let is_expel = ctx.override_dest.as_deref() == Some("expel")
            || var.expel
            || card_after.expel_override
            || card_after.volatile_card
            || def.card_type == CardType::Pet;
        let is_rebound = (ctx.override_dest.as_deref() == Some("rebound") || var.rebound)
            && !card_after.rebounded_this_turn
            && !is_expel;

        if ctx.override_dest.as_deref() == Some("hand") {
            card_after.orig_hand_idx = None;
            if self.hand.len() < self.hand_limit { self.hand.push(card_after); } else { self.discard.push(card_after.code); }
        } else if ctx.override_dest.as_deref() == Some("top_deck") {
            self.deck.insert(0, card_after.code);
            self.foreseen_deck.insert(0, false);
        } else if ctx.override_dest.as_deref() == Some("bottom_deck") {
            self.deck.push(card_after.code);
            self.foreseen_deck.push(false);
        } else if is_rebound {
            card_after.rebounded_this_turn = true;
            card_after.orig_hand_idx = None;
            if self.hand.len() < self.hand_limit { self.hand.push(card_after); } else { self.discard.push(card_after.code); }
        } else if card_after.volatile_card {
            self.destroy_card_code(card_after.code, ctx.depth, db);
        } else if is_expel {
            if def.card_type == CardType::Buff && !self.buff_expelled_this_turn && self.has_enemy_passive("dream_eater") {
                self.buff_expelled_this_turn = true;
                self.max_energy = (self.max_energy - 1).max(1);
            }
            self.expel.push(card_after.code);
            self.fire_hook("on_card_expel", &mut ctx, db);
        } else {
            self.discard.push(card_after.code);
        }

        true
    }

    fn purge_card(&mut self, hand_pos: usize, db: &GameDb) -> bool {
        if hand_pos >= self.hand.len() {
            return false;
        }
        let card = self.hand[hand_pos].clone();
        if !self.card_purgeable(&card, db) {
            return false;
        }
        let cost_before = self.card_energy(&card, db);
        self.hand.remove(hand_pos);
        self.purges_this_round += 1;
        let cap = self.compute_max_energy(db);
        self.energy = (self.energy + 1).min(cap);

        // Official Burning rule: Purging any card reduces Burning by 1!
        if self.burning > 0 {
            self.burning -= 1;
        }

        // Official Daughter of the Void rule: Purging grants +1 Corruption!
        if self.player_class == "daughter" {
            let mut cctx = ExecCtx { amount: 1, ..Default::default() };
            self.fire_hook("on_corruption_increase", &mut cctx, db);
            if !self.corruption_locked && !cctx.locked {
                self.corruption += 1;
                self.fire_hook("on_corruption_increase_post", &mut cctx, db);
            }
        }

        // Enemy passives reacting to Purge
        for e in &mut self.enemies {
            if e.hp <= 0 { continue; }
            if e.passive == "feast_on_the_void" {
                e.passive_counter += 1;
                if e.passive_counter >= 3 {
                    e.passive_counter = 0;
                    e.ap += e.passive_val.max(2);
                }
            } else if e.passive == "infernal_trickster" {
                self.poison += cost_before;
            }
        }

        let mut pctx = ExecCtx {
            card_code: Some(card.code.clone()),
            card_number_clean: card.id.clone(),
            card_energy: cost_before,
            card_has_void_stone: card.void_stone.is_some(),
            card_void_stone: card.void_stone.clone(),
            ..Default::default()
        };
        if let Some((_, var)) = db.lookup_card(&card.code) {
            self.exec_steps(var.hook("on_purge"), &mut pctx, &OwnerKind::None, db);
        }
        if let Some(ref sid) = card.void_stone {
            if let Some(stone) = db.void_stones.get(sid) {
                if !stone.hook("on_purge").is_empty() {
                    if self.haunted > 0 {
                        self.haunted -= 1;
                    } else {
                        self.exec_steps(stone.hook("on_purge"), &mut pctx, &OwnerKind::None, db);
                    }
                }
            }
        }
        self.fire_hook("on_card_purge", &mut pctx, db);
        self.discard.push(card.code);
        true
    }

    fn activate_pet(&mut self, pet_idx: usize, action_idx: usize, target_idx: Option<usize>, db: &GameDb) -> bool {
        if pet_idx >= self.pets.len() || self.pets[pet_idx].actions_left <= 0 {
            return false;
        }
        let pet_code = self.pets[pet_idx].card_code.clone();
        let pet_slot = self.pets[pet_idx].slot;
        let pet_ap = self.pets[pet_idx].ap;
        let pet_base_ap = self.pets[pet_idx].base_ap;
        let Some((_, var)) = db.lookup_card(&pet_code) else { return false };
        let Some(act) = var.pet_actions.get(action_idx) else { return false };

        self.pets[pet_idx].actions_left -= 1;
        let mut pctx = ExecCtx {
            target_enemy: target_idx,
            is_attack: act.is_attack,
            pet_slot: Some(pet_slot),
            pet_ap,
            pet_base_ap,
            pet_action_attack: act.is_attack,
            pet_action_target: act.target == TargetKind::Single,
            ..Default::default()
        };
        self.exec_steps(&act.on_action, &mut pctx, &OwnerKind::Pet(pet_slot), db);
        self.fire_hook("on_pet_action_post", &mut pctx, db);
        true
    }

    fn cast_spell(&mut self, spell_pos: usize, target_idx: Option<usize>, db: &GameDb) -> bool {
        if spell_pos >= self.spells.len() || !self.spells[spell_pos].ready {
            return false;
        }
        let sid = self.spells[spell_pos].id.clone();
        let Some(def) = db.spells.get(&sid) else {
            return false;
        };
        self.spells[spell_pos].ready = false;
        self.spells[spell_pos].cooldown = def.cooldown;
        let mut sctx = ExecCtx {
            target_enemy: target_idx,
            is_attack: true,
            is_spell_cast: true,
            ..Default::default()
        };
        self.exec_steps(&def.ops, &mut sctx, &OwnerKind::None, db);
        if !sctx.cancel_spell {
            self.fire_hook("on_spell_cast_post", &mut sctx, db);
        }
        true
    }

    fn use_potion(&mut self, pot_pos: usize, target_idx: Option<usize>, db: &GameDb) -> bool {
        if pot_pos >= self.potions.len() || !self.potions[pot_pos].ready {
            return false;
        }
        let pid = self.potions[pot_pos].id.clone();
        let Some(def) = db.potions.get(&pid) else {
            return false;
        };
        self.potions[pot_pos].ready = false;
        self.potions_used += 1;
        let mut pctx = ExecCtx { target_enemy: target_idx, ..Default::default() };
        self.exec_steps(&def.on_belt, &mut pctx, &OwnerKind::None, db);
        self.fire_hook("script_potion_belt", &mut pctx, db);
        true
    }

    fn has_purge_listener(&self, db: &GameDb) -> bool {
        self.buffs.iter().any(|b| db.buffs.get(&b.id).map(|d| d.hooks.contains_key("on_card_purge")).unwrap_or(false))
            || self.artifacts.iter().any(|a| db.items.get(&a.id).map(|d| d.hooks.contains_key("on_card_purge")).unwrap_or(false))
    }

    /// Resolve End-of-Turn hooks, Threat, Volatile destruction, Enemy Intents & Passives, Echo Wall,
    /// Bleed/FutureStrike, Scrap discard, Energy Carryover, Start-of-Turn Burning/Poison/Soultithe/DelayBlock,
    /// Cripple/Fear, and Clairvoyant Next-Turn Draw!
    fn end_turn_and_advance(&mut self, db: &GameDb) -> i32 {
        // 1. Hand `on_turn_end` hooks + global `on_player_turn_end`
        let hand_codes: Vec<String> = self.hand.iter().map(|c| c.code.clone()).collect();
        for code in hand_codes {
            if let Some((_, v)) = db.lookup_card(&code) {
                let mut hctx = ExecCtx { card_code: Some(code.clone()), ..Default::default() };
                self.exec_steps(v.hook("on_turn_end"), &mut hctx, &OwnerKind::None, db);
            }
        }
        let mut end_ctx = ExecCtx::default();
        self.fire_hook("on_player_turn_end", &mut end_ctx, db);

        // Destroy all Volatile cards remaining in hand at end of turn!
        let mut kept_hand = Vec::with_capacity(self.hand.len());
        let mut destroyed_vol = Vec::new();
        for c in std::mem::take(&mut self.hand) {
            if c.volatile_card {
                destroyed_vol.push(c.code);
            } else {
                kept_hand.push(c);
            }
        }
        self.hand = kept_hand;
        for vc in destroyed_vol {
            self.destroy_card_code(vc, 0, db);
        }

        // Enemy passive `chiaroscuro`: gains AP equal to leftover player energy
        if self.energy > 0 {
            for e in &mut self.enemies {
                if e.hp > 0 && e.passive == "chiaroscuro" {
                    e.ap += self.energy;
                }
            }
        }
        // Enemy passive `planar_shift`: auto-discards hand at end of turn
        if self.has_enemy_passive("planar_shift") {
            while !self.hand.is_empty() {
                self.discard_hand_card(0, true, 0, db);
            }
        }

        // End-of-turn player status expirations (Hex, Confusion, Corruption Lock, Chain/Zen, Poison -1)
        self.hex = 0;
        self.confuse = 0;
        self.buffs.retain(|b| b.id != "026");
        self.corruption_locked = false;
        self.chain_count = 0;
        self.chain_type.clear();
        if self.zen {
            self.exit_zen(0, db);
        }
        if self.poison > 0 {
            self.poison -= 1;
        }

        // Resolve current Threat -> HP loss (amplified by player Vulnerable using `ceil()`!)
        let raw_threat = self.threat.max(0);
        let threat_taken = if self.vulnerable_player > 0 && raw_threat > 0 {
            ((raw_threat as f64) * 1.5 - 1e-9).ceil() as i32
        } else {
            raw_threat
        };
        self.hp -= threat_taken;
        self.threat = 0;
        if threat_taken > 0 {
            let mut hctx = ExecCtx { amount: threat_taken, ..Default::default() };
            self.fire_hook("on_threat_trigger", &mut hctx, db);
            self.fire_hook("on_hp_loss", &mut hctx, db);
            for e in &mut self.enemies {
                if e.hp > 0 && e.passive == "corrupted_visions" { e.frenzy += 1; }
            }
        }
        if self.hp <= 0 {
            self.try_player_death_save(0, db);
        }
        if self.hp <= 0 || self.all_enemies_dead() {
            return threat_taken;
        }

        // 2. Future Strike (every EVEN round, or via `script_future_strike_trigger` buff/item)
        let force_fs = self.buffs.iter().any(|b| db.buffs.get(&b.id).map(|d| d.hooks.contains_key("script_future_strike_trigger")).unwrap_or(false))
            || self.artifacts.iter().any(|a| db.items.get(&a.id).map(|d| d.hooks.contains_key("script_future_strike_trigger")).unwrap_or(false));
        let trigger_fs = (self.round % 2) == 0 || force_fs;

        // 3. Enemy Turn (Fortitude clear, Future Strike, Enemy Intents/Echo Wall/Abilities, Bleed, Debuff tick)
        let banes_in_hand = self.hand.iter().filter(|c| db.lookup_card(&c.code).map(|(d, _)| matches!(d.card_type, CardType::Affliction | CardType::Void)).unwrap_or(false)).count() as i32;
        let hand_len = self.hand.len() as i32;
        let initial_enemy_count = self.enemies.len();

        for i in 0..initial_enemy_count {
            if self.enemies[i].hp <= 0 { continue; }
            // Official rule: Enemy Fortitude clears at the start of the enemy's turn!
            self.enemies[i].block = 0;

            if trigger_fs && self.enemies[i].future_strike > 0 {
                let fs = self.enemies[i].future_strike;
                self.enemies[i].future_strike = 0;
                self.deal_direct_hp_damage_to_enemy(i, fs, 0, db);
                if self.enemies[i].hp <= 0 { continue; }
            }

            // Enemy start-of-turn passives (`GameState_EnemyPrePassive`)
            let pre_passive = self.enemies[i].passive.clone();
            match pre_passive.as_str() {
                "feast_on_the_flesh" if threat_taken > 0 => self.enemies[i].ap += 1,
                "regeneration" => {
                    let h = ((self.enemies[i].max_hp as f64) * 0.05).ceil() as i32;
                    self.enemies[i].hp = (self.enemies[i].hp + h.max(1)).min(self.enemies[i].max_hp);
                }
                "infinite_rock" => {
                    let h = ((self.enemies[i].max_hp as f64) * 0.04).ceil() as i32;
                    self.enemies[i].hp = (self.enemies[i].hp + h.max(1)).min(self.enemies[i].max_hp);
                }
                "mounds_of_flesh" if self.enemies[i].intent_type == "attack" => {
                    let f = ((self.enemies[i].max_hp as f64) * 0.10).ceil() as i32;
                    self.enemies[i].block += f.max(1);
                }
                // Blightwort (`carnivorous`): consume leftmost living Gloomshroom, +1 Frenzy!
                "carnivorous" => {
                    if let Some(g_idx) = self.enemies.iter().position(|e| {
                        e.hp > 0 && (e.enemy_id == "gloomshroom" || e.name.to_lowercase().contains("gloomshroom"))
                    }) {
                        self.enemies[g_idx].hp = 0;
                        self.enemies[i].frenzy += 1;
                    }
                }
                // Phobos (`carcinization`): if attacking with >= 2 living minions, fire minion pre-attack passives
                // (`aichmophobia`, `nyctophobia`, `basophobia`, `megalophobia`)!
                "carcinization" if self.enemies[i].intent_type == "attack" => {
                    let minion_indices: Vec<usize> = self
                        .enemies
                        .iter()
                        .enumerate()
                        .filter(|&(j, e)| j != i && e.hp > 0 && e.minion)
                        .map(|(j, _)| j)
                        .collect();
                    if minion_indices.len() >= 2 {
                        for mj in minion_indices {
                            let mp = self.enemies[mj].passive.clone();
                            let mv = self.enemies[mj].passive_val;
                            let m_max_hp = self.enemies[mj].max_hp;
                            match mp.as_str() {
                                "aichmophobia" => {
                                    let gain = mv.max(2);
                                    for e in &mut self.enemies {
                                        if e.hp > 0 { e.ap += gain; }
                                    }
                                }
                                "nyctophobia" => {
                                    for _ in 0..mv.max(3) {
                                        self.discard.push("951[0]".to_string());
                                    }
                                }
                                "basophobia" => {
                                    self.apply_player_debuff("fumble", mv.max(2), 0, db);
                                }
                                "megalophobia" => {
                                    let heal = ((m_max_hp as f64) * 0.5).ceil() as i32;
                                    for e in &mut self.enemies {
                                        if e.hp > 0 {
                                            e.hp = (e.hp + heal.max(1)).min(e.max_hp);
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
                // `fish_are_friends` (Bruce) and `patience` (Queen of Ages Weaver) manifest through their queued abilities below
                "fish_are_friends" | "patience" | "loose_backpack" | "basophobia" => {}
                _ => {}
            }

            // Execute Enemy Queued Intent!
            let itype = self.enemies[i].intent_type.clone();
            let ab_key = self.enemies[i].ability_queued.clone();
            if itype == "attack" {
                // Queen of Ages Weaver (`cull`): Unravel lowest-AP Pet before attacking!
                if ab_key == "cull" && !self.pets.is_empty() {
                    if let Some((pos, _)) = self.pets.iter().enumerate().min_by_key(|(_, p)| p.ap) {
                        self.unravel_pet_at(pos, Some(i), 0, db);
                    }
                }
                // Phobos `manifest_giant`: give all allies Fortitude 10% of Phobos's max HP before attacking
                if ab_key == "manifest_giant" {
                    let f = ((self.enemies[i].max_hp as f64) * 0.10).ceil() as i32;
                    for e in &mut self.enemies {
                        if e.hp > 0 { e.block += f.max(1); }
                    }
                }
                let mut base_ap = self.enemies[i].ap;
                if self.enemies[i].passive == "scared_of_red" {
                    base_ap = (base_ap - self.burning).max(0);
                }
                // Official Weak rule: -25% AP rounded UP via `ceil()`, min 1!
                let eff_ap = if self.enemies[i].weak > 0 {
                    ((base_ap as f64) * 0.75 - 1e-9).ceil().max(1.0) as i32
                } else {
                    base_ap.max(0)
                };
                let dyn_frenzy = match self.enemies[i].passive.as_str() {
                    "i_pull_the_strings" => 1 + banes_in_hand,
                    "drawn_to_the_flame" => 1 + self.burning,
                    "spare_parts" => 1 + hand_len,
                    _ => self.enemies[i].frenzy,
                };
                // Phobos `manifest_dark` / `manifest_fall` / `manifest_giant` attack with Frenzy 1
                let eff_fr = if matches!(ab_key.as_str(), "manifest_dark" | "manifest_fall" | "manifest_giant") {
                    1
                } else {
                    (dyn_frenzy - self.enemies[i].slow).max(1)
                };
                let atk = if self.stealth > 0 { 0 } else { (eff_ap * eff_fr).max(0) };
                self.threat += atk;

                // Official Echo Wall rule: attacking enemy suffers damage equal to Threat it inflicts!
                if atk > 0 && self.echo_wall > 0 && self.enemies[i].hp > 0 {
                    let mut ewctx = ExecCtx { target_enemy: Some(i), from_echo_wall: true, amount: atk, ..Default::default() };
                    self.deal_damage_to_enemy(i, atk, false, false, false, false, &mut ewctx, db);
                }

                if self.enemies[i].hp > 0 {
                    if self.enemies[i].passive == "the_need_to_survive" {
                        self.enemies[i].frenzy = 1;
                    }
                    if self.enemies[i].passive == "fight_me_fair" {
                        let target_fr = self.enemies[i].passive_val.max(2);
                        if self.enemies[i].frenzy > target_fr {
                            self.enemies[i].ap += self.enemies[i].frenzy - target_fr;
                            self.enemies[i].frenzy = target_fr;
                        }
                    }
                    // Secondary effects on Phobos manifest attacks (`manifest_dark`, `manifest_fall`)
                    if let Some(ab) = db.enemy_abilities.get(&ab_key) {
                        let aval = ab.value_for_tier(self.floor.saturating_sub(1) as usize).max(1);
                        if ab_key == "manifest_dark" {
                            for _ in 0..aval { self.discard.push("950[0]".to_string()); }
                        } else if ab_key == "manifest_fall" {
                            self.apply_player_debuff("fumble", aval, 0, db);
                        }
                        for tc in &ab.tooltip_cards {
                            self.discard.push(tc.clone());
                        }
                    }
                    // Phobos (`carcinization`) post-attack passive (`GameState_EnemyPostPassive`):
                    // Spawn correlating minion with `+20% * battle_round` max HP in an empty slot, then +AP!
                    if self.enemies[i].passive == "carcinization" {
                        let minion_id = match ab_key.as_str() {
                            "manifest_spikes" => Some("aichmophobia"),
                            "manifest_dark" => Some("nyctophobia"),
                            "manifest_fall" => Some("basophobia"),
                            "manifest_giant" => Some("megalophobia"),
                            _ => Some("aichmophobia"),
                        };
                        if let Some(mid) = minion_id {
                            let scale = 1.0 + 0.20 * (self.round.max(0) as f64);
                            self.spawn_enemy(mid, scale, 0, db);
                        }
                        self.enemies[i].ap += self.enemies[i].passive_val.max(1);
                    }
                }
                let mut actx = ExecCtx { target_enemy: Some(i), amount: atk, ..Default::default() };
                self.fire_hook("on_enemy_attack_post", &mut actx, db);
            } else if let Some(ab) = db.enemy_abilities.get(&ab_key) {
                let val = ab.value_for_tier(self.floor.saturating_sub(1) as usize).max(1);
                let dlow = ab.desc.to_lowercase();
                let tcards = ab.tooltip_cards.clone();
                let ab_type = ab.ability_type.clone();
                match ab_type.as_str() {
                    "healing" => {
                        self.enemies[i].hp = (self.enemies[i].hp + val).min(self.enemies[i].max_hp);
                    }
                    "buff" => {
                        let mult = if self.enemies[i].passive == "engraved" { 2 } else { 1 };
                        if dlow.contains("fortitude") || dlow.contains("block") {
                            self.enemies[i].block += val * mult;
                        } else if dlow.contains("frenzy") && self.enemies[i].passive != "do_it_once_do_it_right" {
                            self.enemies[i].frenzy += val;
                        } else if dlow.contains("evasive") {
                            self.enemies[i].evasive += val;
                        } else if dlow.contains("taunt") {
                            self.enemies[i].taunt += val;
                        } else {
                            self.enemies[i].ap += val;
                        }
                    }
                    "debuff" => {
                        for tc in &tcards {
                            self.discard.push(tc.clone());
                        }
                        // Bruce (`encircle`, passive `fish_are_friends`): Vulnerable 2 + spawn 2 Ghostly Piranha!
                        if ab_key == "encircle" {
                            self.apply_player_debuff("vulnerable", 2, 0, db);
                            for _ in 0..2 {
                                self.spawn_enemy("ghostly_piranha_bruce", 1.0, 0, db);
                            }
                        } else {
                            if dlow.contains("burning") { self.apply_player_debuff("burning", val, 0, db); }
                            if dlow.contains("poison") { self.apply_player_debuff("poison", val, 0, db); }
                            if dlow.contains("vulnerable") { self.apply_player_debuff("vulnerable", val, 0, db); }
                            if dlow.contains("cripple") { self.apply_player_debuff("cripple", val, 0, db); }
                            if dlow.contains("fumble") { self.apply_player_debuff("fumble", val, 0, db); }
                            if dlow.contains("hex") { self.apply_player_debuff("hex", val, 0, db); }
                            if dlow.contains("stun") { self.apply_player_debuff("stun", val, 0, db); }
                            if dlow.contains("confus") { self.apply_player_debuff("confuse", val, 0, db); }
                            if dlow.contains("fear") { self.apply_player_debuff("fear", val, 0, db); }
                            if dlow.contains("haunted") { self.apply_player_debuff("haunted", val, 0, db); }
                        }
                        // Queen of Ages Weaver (`snip_the_strings`, passive `patience`): Unravel all but 1 Pet!
                        if ab_key == "snip_the_strings" {
                            while self.pets.len() > 1 {
                                if let Some((pos, _)) = self.pets.iter().enumerate().min_by_key(|(_, p)| p.ap) {
                                    self.unravel_pet_at(pos, Some(i), 0, db);
                                } else {
                                    break;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }

            if self.enemies[i].hp <= 0 {
                continue;
            }

            // Bleed triggers after enemy turn (always reduces by 1 on trigger!)
            if self.enemies[i].bleed > 0 {
                let bl = self.enemies[i].bleed;
                self.deal_direct_hp_damage_to_enemy(i, bl, 0, db);
                if self.enemies[i].hp > 0 {
                    self.enemies[i].bleed = (self.enemies[i].bleed - 1).max(0);
                }
            }
            // Tick enemy debuffs (extra tick if `the_void_fills_us_all`)
            let tick = 1 + if self.enemies[i].passive == "the_void_fills_us_all" { self.enemies[i].passive_val.max(1) } else { 0 };
            if self.enemies[i].weak > 0 { self.enemies[i].weak = (self.enemies[i].weak - tick).max(0); }
            if self.enemies[i].vulnerable > 0 && self.enemies[i].passive != "endless_suffering" {
                self.enemies[i].vulnerable = (self.enemies[i].vulnerable - tick).max(0);
            }
            if self.enemies[i].slow > 0 { self.enemies[i].slow = (self.enemies[i].slow - tick).max(0); }
            if self.enemies[i].fatigue > 0 { self.enemies[i].fatigue = (self.enemies[i].fatigue - tick).max(0); }
        }

        // Official Scrap rule: automatically discarded at the end of enemy turn!
        let mut idx = 0;
        while idx < self.hand.len() {
            let is_scrap = db.lookup_card(&self.hand[idx].code).map(|(_, v)| v.scrap).unwrap_or(false);
            if is_scrap {
                self.discard_hand_card(idx, true, 0, db);
            } else {
                idx += 1;
            }
        }

        self.check_shii_kills(0, db);
        if self.all_enemies_dead() {
            return threat_taken;
        }

        // 4. Start of Next Player Turn
        self.round += 1;
        // Official start-of-turn Threat sources: Soultithe + Burning + Poison + Instability 012 (`Eroding Sanity`)!
        self.threat += self.soultithe + self.burning + self.poison;
        if self.instab_eroding_sanity > 0 {
            let start_round = 6 - self.instab_eroding_sanity.clamp(1, 3); // lvl 1 -> 5, lvl 2 -> 4, lvl 3 -> 3
            if self.round >= start_round {
                self.threat += self.round - start_round + 1;
            }
        }

        // Delay Block resolves at start of turn (via `apply_block` for Echo Armor / Congeal / Amplify / Tranquilize!)
        if self.delay_block > 0 {
            let db_amt = self.delay_block;
            self.delay_block = self.delay_delay_block;
            self.delay_delay_block = 0;
            self.apply_block(db_amt, false, true, 0, db);
        } else if self.delay_delay_block > 0 {
            self.delay_block = self.delay_delay_block;
            self.delay_delay_block = 0;
        }

        // Echo Wall decays by 1 at start of player turn!
        if self.echo_wall > 0 {
            self.echo_wall -= 1;
        }

        // Rage resets to Delay Rage (Combo PERSISTS across turns!)
        self.rage = self.delay_rage;
        self.delay_rage = 0;
        self.zeal = 0;
        for z in &mut self.zeals { z.triggered = false; }
        self.stealth = (self.stealth - 1).max(0);
        self.vulnerable_player = (self.vulnerable_player - 1).max(0);
        self.cards_this_round = 0;
        self.abilities_played = 0;
        self.attacks_played = 0;
        self.buffs_played = 0;
        self.pets_played = 0;
        self.purges_this_round = 0;
        self.discards_this_round = 0;
        self.draws_this_round = 0;
        self.pets_woven_this_round = 0;
        self.pets_unravelled_this_round = 0;
        self.buff_expelled_this_turn = false;

        // Official Energy Carryover rule: gain `2 + bonuses - stun` energy (capped at max_energy),
        // clear Stun, and decay Overcharge by 1!
        let max_e = self.compute_max_energy(db);
        let gain = self.compute_energy_gain_per_turn(db);
        self.energy = (self.energy + gain).min(max_e);
        self.stun = 0;
        if self.overcharge > 0 {
            self.overcharge -= 1;
            if self.overcharge == 0 {
                self.buffs.retain(|b| b.id != "022");
            }
        }

        for s in &mut self.spells {
            if s.cooldown > 0 { s.cooldown -= 1; }
            if s.cooldown == 0 { s.ready = true; }
        }
        for p in &mut self.pets {
            p.actions_left = p.max_actions;
        }
        let adaption_active = self.instab_adaption > 0
            && self.round >= (7 - self.instab_adaption.clamp(1, 3)); // lvl 1 -> 6, lvl 2 -> 5, lvl 3 -> 4
        for e in &mut self.enemies {
            if e.hp <= 0 { continue; }
            // Instability 019 (`Adaption`): lower all enemy debuffs by an extra 1 at start of turn!
            if adaption_active {
                if e.weak > 0 { e.weak -= 1; }
                if e.vulnerable > 0 && e.passive != "endless_suffering" { e.vulnerable -= 1; }
                if e.slow > 0 { e.slow -= 1; }
                if e.congeal > 0 { e.congeal -= 1; }
                if e.amplify > 0 { e.amplify -= 1; }
                if e.tranquilize > 0 { e.tranquilize -= 1; }
                if e.shock > 0 { e.shock -= 1; }
                if e.bleed > 0 { e.bleed -= 1; }
            }
            e.dmg_taken_this_turn = 0;
            e.attacks_taken_this_turn = 0;
            if e.passive == "blessed_plating" {
                e.blessed_shield = e.blessed_shield.max(1);
            }
            e.quick_anger_ready = e.passive == "quick_to_anger";
            e.shackled_ready = e.passive == "shackled";
            match e.passive.as_str() {
                "void_ancient" => e.ap += e.passive_val.max(1),
                "armour_plating" => {
                    let f = ((e.max_hp as f64) * 0.05).ceil() as i32;
                    e.block += f.max(1);
                }
                "endless_swarm" => e.frenzy += 2,
                "under_his_eye" => e.frenzy += 1,
                "scapegoat" => e.taunt = e.passive_val.max(2),
                "ashes_to_ashes" => e.taunt = 1,
                "kaboom" => {
                    let loss = ((e.max_hp as f64) * 0.15).ceil() as i32;
                    e.hp = (e.hp - loss.max(1)).max(1);
                }
                "the_void_fills_us_all" => e.ap += 1,
                "burning_passion" => {
                    e.ap += 1;
                    self.burning += e.passive_val.max(2);
                }
                _ => {}
            }
        }
        for c in &mut self.hand {
            c.rebounded_this_turn = false;
            c.stone_used_this_turn = false;
        }

        // Reset `ready` / `counter` ONLY on buffs & artifacts with `turn_ready` / `turn_reset`
        // (NEVER re-arm `battle_ready` once-per-battle items!)
        for b in &mut self.buffs {
            if db.buffs.get(&b.id).map(|d| d.turn_ready).unwrap_or(false) {
                b.ready = true;
            }
        }
        for a in &mut self.artifacts {
            if let Some(def) = db.items.get(&a.id) {
                if def.turn_ready {
                    a.ready = true;
                }
                if def.turn_reset {
                    a.counter = 0;
                }
            }
        }
        let mut sctx = ExecCtx::default();
        self.fire_hook("on_player_upkeep", &mut sctx, db);
        self.fire_hook("on_player_turn_start", &mut sctx, db);

        // Official Cripple rule: draw X fewer cards at start of turn, then clear Cripple!
        let draw_cnt = (self.draw_per_turn + self.bonus_draw + self.delay_draw - self.cripple).max(0);
        self.cripple = 0;
        self.bonus_draw = 0;
        self.delay_draw = 0;
        self.draw_cards(draw_cnt, db);

        // Official Fear rule: after drawing, discard cards equal to Fear, then clear Fear!
        let fear_disc = self.fear.max(0) as usize;
        self.fear = 0;
        for _ in 0..fear_disc {
            if let Some(idx) = self.pick_best_discard_index(db) {
                self.discard_hand_card(idx, true, 0, db);
            }
        }

        self.fire_hook("on_player_turn_draw", &mut sctx, db);
        self.fire_hook("on_player_turn_start_post", &mut sctx, db);
        threat_taken
    }

    /// Rich heuristic evaluation of a fight state (incorporates all 5 classes, pets, buffs, enemy passives, dots).
    fn score(&self, initial_hp: i32, db: &GameDb) -> f64 {
        if self.all_enemies_dead() {
            return 250_000.0
                + (self.hp as f64) * 150.0
                - (self.potions_used as f64) * 95.0
                - if self.death_save_used { 2500.0 } else { 0.0 }
                + (self.essence_gained as f64) * 0.05;
        }
        if self.hp <= 0 {
            return -250_000.0 + (self.dmg_dealt_total as f64) * 2.0;
        }
        let eff_threat = if self.vulnerable_player > 0 && self.threat > 0 {
            ((self.threat as f64) * 1.5 - 1e-9).ceil() as i32
        } else {
            self.threat.max(0)
        };
        let hp_after_threat = self.hp - eff_threat;
        let surv_score = if hp_after_threat <= 0 {
            -180_000.0 + (hp_after_threat as f64) * 500.0
        } else {
            15_000.0 + (hp_after_threat as f64) * 120.0
                - ((initial_hp - hp_after_threat).max(0) as f64) * 38.0
        };
        let kills = self.enemies.iter().filter(|e| e.hp <= 0).count() as f64;
        let enemy_rem_hp: i32 = self.enemies.iter().map(|e| e.hp.max(0) + e.block.max(0) / 2).sum();
        let enemy_threat_next: i32 = self
            .enemies
            .iter()
            .filter(|e| e.hp > 0)
            .map(|e| {
                let eff_ap = if e.weak > 0 { ((e.ap as f64) * 0.75 - 1e-9).ceil().max(1.0) as i32 } else { e.ap };
                let eff_fr = (e.frenzy - e.slow).max(1);
                eff_ap * eff_fr
            })
            .sum();
        let future_dots: i32 = self
            .enemies
            .iter()
            .filter(|e| e.hp > 0)
            .map(|e| {
                e.bleed * 2
                    + e.shii
                    + e.future_strike
                    + e.shock
                    + (e.congeal + e.amplify + e.tranquilize) * 3
                    + e.infests.len() as i32 * 6
            })
            .sum();
        let pet_board_value: f64 = self.pets.iter().map(|p| 24.0 + (p.ap as f64) * 6.0).sum();
        let kept_hand_val: f64 = self
            .hand
            .iter()
            .filter(|c| !c.volatile_card && db.lookup_card(&c.code).map(|(d, _)| !matches!(d.card_type, CardType::Affliction | CardType::Void)).unwrap_or(false))
            .count() as f64
            * 6.0;
        let class_setup = (self.energy as f64) * 16.0
            + kept_hand_val
            + (self.combo as f64) * 22.0
            + (self.delay_block as f64) * 22.0
            + (self.delay_delay_block as f64) * 14.0
            + (self.echo_wall as f64) * 26.0
            + (self.overcharge as f64) * 28.0
            + (self.delay_rage as f64) * 0.45
            + (self.death_strike as f64) * 26.0
            + (self.zeal as f64) * 12.0
            + (if self.zen { 40.0 } else { (self.chain_count as f64) * 9.0 })
            + (self.stealth as f64) * 35.0
            + (self.void_coins as f64) * 6.0
            + (self.buffs.len() as f64) * 10.0
            - (self.soultithe as f64) * 8.0
            - (self.burning as f64) * 14.0
            - (self.poison as f64) * 14.0
            - (self.cripple as f64) * 10.0
            - (self.stun as f64) * 14.0
            - (self.fear as f64) * 10.0;

        surv_score
            + kills * 480.0
            + (self.dmg_dealt_total as f64) * 18.0
            - (enemy_rem_hp as f64) * 13.0
            - (enemy_threat_next as f64) * 16.0
            + (future_dots as f64) * 9.5
            + pet_board_value
            + class_setup
            - (self.potions_used as f64) * 110.0
            - if self.death_save_used { 2500.0 } else { 0.0 }
            + (self.essence_gained as f64) * 0.05
    }
}

#[derive(Debug, Clone)]
struct SearchNode {
    sim: SimFight,
    steps: Vec<PlannedStep>,
}

/// Public card intrinsic value heuristic (shared by solver & autoplayer for interactive Discard/Sift/Vision/Recur prompts).
pub fn card_choice_score(code: &str, db: &GameDb) -> f64 {
    let Some((def, var)) = db.lookup_card(code) else { return 2.0 };
    if matches!(def.card_type, CardType::Void | CardType::Affliction) {
        return -5.0;
    }
    let mut v = 5.0;
    if !var.hook("on_discard").is_empty() { v -= 4.0; }
    if var.swift { v += 3.0; }
    if var.energy == 0 { v += 2.5; }
    if var.is_x_cost { v += 3.0; }
    if def.rarity == "rare" { v += 3.5; }
    else if def.rarity == "uncommon" { v += 1.5; }
    if def.card_type == CardType::Pet { v += var.pet_ap as f64 * 0.6; }
    if parse_card_code(code).upgraded { v += 1.5; }
    v
}

/// Predict the exact next `n` cards to be drawn (crossing a live WELL512a `Seed_Set_Battle` + `RigAndShuffle` if deck runs dry!).
pub fn preview_upcoming_draws(st: &LiveBattleState, db: &GameDb, n: usize) -> Vec<UpcomingDraw> {
    let mut deck = st.deck.clone();
    let mut discard = st.discard.clone();
    let mut rng = Well512::from_live(st.well_state, st.well_index);
    let mut out = Vec::with_capacity(n);
    let mut shuffled = false;

    for i in 0..n {
        if deck.is_empty() {
            if discard.is_empty() {
                break;
            }
            if st.has_battle_seed {
                rng = Well512::from_battle_seed(st.run_seed, st.room_seedbump, st.battle_round.max(1), 0);
            }
            rng.rig_and_shuffle(&mut discard, |code| {
                let p = parse_card_code(code);
                db.lookup_card(code).map(|(_, v)| v.rigged).unwrap_or(false)
                    || p.void_stone
                        .as_ref()
                        .and_then(|sid| db.void_stones.get(sid))
                        .map(|s| s.rigged)
                        .unwrap_or(false)
            });
            deck.append(&mut discard);
            shuffled = true;
        }
        if deck.is_empty() {
            break;
        }
        let code = deck.remove(0);
        out.push(UpcomingDraw {
            pos: i + 1,
            card_name: db.card_name(&code),
            after_shuffle: shuffled,
        });
    }
    out
}

/// Run beam search for a single turn, returning best Lethal state (if any) + top end-of-turn states.
fn search_turn(
    start: SimFight,
    db: &GameDb,
    beam_width: usize,
    max_depth: usize,
    initial_hp: i32,
    deadline: Instant,
    nodes: &mut usize,
) -> (Option<SearchNode>, Vec<SearchNode>) {
    let mut best_lethal: Option<SearchNode> = None;
    let mut completed: Vec<SearchNode> = Vec::new();
    let mut visited: HashMap<u64, f64> = HashMap::with_capacity(4096);

    let mut frontier = vec![SearchNode {
        sim: start,
        steps: Vec::new(),
    }];

    for _depth in 0..max_depth {
        if frontier.is_empty() || Instant::now() >= deadline {
            break;
        }
        let mut next_layer: Vec<SearchNode> = Vec::new();

        for node in &frontier {
            if Instant::now() >= deadline {
                break;
            }
            *nodes += 1;
            if node.sim.all_enemies_dead() {
                let sc = node.sim.score(initial_hp, db);
                if best_lethal.as_ref().is_none_or(|b| sc > b.sim.score(initial_hp, db)) {
                    best_lethal = Some(node.clone());
                }
                continue;
            }
            completed.push(node.clone());

            let legal_targets = node.sim.legal_attack_targets();

            // 1. Activate ready Weaver Pets!
            for pi in 0..node.sim.pets.len() {
                if node.sim.pets[pi].actions_left <= 0 {
                    continue;
                }
                let pcode = node.sim.pets[pi].card_code.clone();
                let Some((_, pvar)) = db.lookup_card(&pcode) else { continue };
                for (ai, act) in pvar.pet_actions.iter().enumerate() {
                    let targets: Vec<Option<usize>> = if act.target == TargetKind::Single {
                        legal_targets.iter().copied().map(Some).collect()
                    } else {
                        vec![None]
                    };
                    for tgt in targets {
                        let mut ns = node.sim.clone();
                        if ns.activate_pet(pi, ai, tgt, db) {
                            let sc = ns.score(initial_hp, db);
                            let h = ns.state_hash();
                            if visited.get(&h).is_none_or(|&prev| sc > prev + 0.01) {
                                visited.insert(h, sc);
                                let mut stp = node.steps.clone();
                                let pname = node.sim.pets[pi].name.clone();
                                let tlabel = tgt.map(|ti| format!(" → {}", node.sim.enemies[ti].name)).unwrap_or_default();
                                stp.push(PlannedStep {
                                    step_num: stp.len() + 1,
                                    label: format!("Pet {pname}: {}{tlabel}", act.key),
                                    detail: format!("HP {} | Threat {} | Dmg {}", ns.hp, ns.threat, ns.dmg_dealt_total),
                                    kind: StepKind::PetAction {
                                        pet_slot: node.sim.pets[pi].slot,
                                        pet_name: pname,
                                        action_key: act.key.clone(),
                                        target_enemy: tgt.map(|ti| node.sim.enemies[ti].orig_idx),
                                    },
                                    src_xy: Some(node.sim.pets[pi].orig_xy),
                                    dst_xy: tgt.map(|ti| node.sim.enemies[ti].orig_xy),
                                });
                                next_layer.push(SearchNode { sim: ns, steps: stp });
                            }
                        }
                    }
                }
            }

            // 2. Cast ready spells
            for si in 0..node.sim.spells.len() {
                if !node.sim.spells[si].ready {
                    continue;
                }
                let sid = &node.sim.spells[si].id;
                let needs_target = db.spells.get(sid).map(|d| d.target).unwrap_or(false);
                let targets: Vec<Option<usize>> = if needs_target {
                    legal_targets.iter().copied().map(Some).collect()
                } else {
                    vec![None]
                };
                for tgt in targets {
                    let mut ns = node.sim.clone();
                    if ns.cast_spell(si, tgt, db) {
                        let sc = ns.score(initial_hp, db);
                        let h = ns.state_hash();
                        if visited.get(&h).is_none_or(|&prev| sc > prev + 0.01) {
                            visited.insert(h, sc);
                            let mut stp = node.steps.clone();
                            let sname = node.sim.spells[si].name.clone();
                            let tlabel = tgt.map(|ti| format!(" → {}", node.sim.enemies[ti].name)).unwrap_or_default();
                            stp.push(PlannedStep {
                                step_num: stp.len() + 1,
                                label: format!("Spell: {sname}{tlabel}"),
                                detail: format!("HP {} | Threat {} | {}E", ns.hp, ns.threat, ns.energy),
                                kind: StepKind::CastSpell {
                                    spell_idx: node.sim.spells[si].orig_idx,
                                    spell_name: sname,
                                    target_enemy: tgt.map(|ti| node.sim.enemies[ti].orig_idx),
                                },
                                src_xy: Some(node.sim.spells[si].orig_xy),
                                dst_xy: tgt.map(|ti| node.sim.enemies[ti].orig_xy),
                            });
                            next_layer.push(SearchNode { sim: ns, steps: stp });
                        }
                    }
                }
            }

            // 3. Drink ready belt potions (supporting targeted belt potions like potion 007!)
            for pi in 0..node.sim.potions.len() {
                if !node.sim.potions[pi].ready {
                    continue;
                }
                let pid = &node.sim.potions[pi].id;
                let needs_target = db.potions.get(pid).map(|d| d.belt_target).unwrap_or(false);
                let targets: Vec<Option<usize>> = if needs_target {
                    legal_targets.iter().copied().map(Some).collect()
                } else {
                    vec![None]
                };
                for tgt in targets {
                    let mut ns = node.sim.clone();
                    if ns.use_potion(pi, tgt, db) {
                        let sc = ns.score(initial_hp, db);
                        let h = ns.state_hash();
                        if visited.get(&h).is_none_or(|&prev| sc > prev + 0.01) {
                            visited.insert(h, sc);
                            let mut stp = node.steps.clone();
                            let pname = node.sim.potions[pi].name.clone();
                            let tlabel = tgt.map(|ti| format!(" → {}", node.sim.enemies[ti].name)).unwrap_or_default();
                            stp.push(PlannedStep {
                                step_num: stp.len() + 1,
                                label: format!("Potion: {pname}{tlabel}"),
                                detail: format!("HP {} | Threat {} | {}E", ns.hp, ns.threat, ns.energy),
                                kind: StepKind::UsePotion {
                                    potion_idx: node.sim.potions[pi].orig_idx,
                                    potion_name: pname,
                                    target_enemy: tgt.map(|ti| node.sim.enemies[ti].orig_idx),
                                },
                                src_xy: Some(node.sim.potions[pi].orig_xy),
                                dst_xy: tgt.map(|ti| node.sim.enemies[ti].orig_xy),
                            });
                            next_layer.push(SearchNode { sim: ns, steps: stp });
                        }
                    }
                }
            }

            // 4. Play or Purge hand cards (deduplicate by FULL card state, not just code!)
            let mut seen_play_keys = Vec::new();
            let mut seen_purge_keys = Vec::new();
            let can_gain_energy = node.sim.energy < node.sim.compute_max_energy(db);
            let purge_for_other_benefit = node.sim.burning > 0
                || node.sim.player_class == "daughter"
                || node.sim.hand.len() >= node.sim.hand_limit.saturating_sub(1)
                || node.sim.has_enemy_passive("grim_glow")
                || node.sim.has_enemy_passive("spare_parts")
                || node.sim.has_purge_listener(db);

            for hi in 0..node.sim.hand.len() {
                let c = &node.sim.hand[hi];
                let cost = node.sim.card_energy(c, db);
                let cname = db.card_name(&c.code);
                let card_dedup_key = (
                    c.code.clone(),
                    c.foreseen,
                    c.energy_override,
                    c.stored_value,
                    c.pet_ap_buff,
                    c.volatile_card,
                    c.expel_override,
                    c.rebounded_this_turn,
                    c.stone_used_this_turn,
                );

                // 4a. Play card
                if !c.unplayable && (node.sim.hex > 0 || node.sim.energy >= cost) && !seen_play_keys.contains(&card_dedup_key) {
                    seen_play_keys.push(card_dedup_key.clone());
                    let target_kind = db.lookup_card(&c.code).map(|(d, _)| d.target).unwrap_or(TargetKind::None);
                    let targets: Vec<Option<usize>> = if target_kind == TargetKind::Single && node.sim.hex == 0 {
                        legal_targets.iter().copied().map(Some).collect()
                    } else {
                        vec![None]
                    };
                    for tgt in targets {
                        let mut ns = node.sim.clone();
                        if ns.play_card(hi, tgt, db) {
                            let sc = ns.score(initial_hp, db);
                            let h = ns.state_hash();
                            if visited.get(&h).is_none_or(|&prev| sc > prev + 0.01) {
                                visited.insert(h, sc);
                                let mut stp = node.steps.clone();
                                let tlabel = tgt
                                    .map(|ti| format!(" → {}", node.sim.enemies[ti].name))
                                    .unwrap_or_default();
                                stp.push(PlannedStep {
                                    step_num: stp.len() + 1,
                                    label: format!("Play {cname}{tlabel}"),
                                    detail: format!(
                                        "{}E left | Threat {} | Dmg {}",
                                        ns.energy, ns.threat, ns.dmg_dealt_total
                                    ),
                                    kind: StepKind::PlayCard {
                                        hand_idx: c.orig_hand_idx.unwrap_or(hi),
                                        card_name: cname.clone(),
                                        target_enemy: tgt.map(|ti| node.sim.enemies[ti].orig_idx),
                                    },
                                    src_xy: c.orig_xy,
                                    dst_xy: tgt.map(|ti| node.sim.enemies[ti].orig_xy),
                                });
                                next_layer.push(SearchNode { sim: ns, steps: stp });
                            }
                        }
                    }
                }

                // 4b. Purge card for +1 Energy (or on_purge effect / Burning / Daughter Corruption / hand space)
                let has_purge_fx = node.sim.card_has_purge_effect(c, db);
                if node.sim.card_purgeable(c, db)
                    && (can_gain_energy || has_purge_fx || purge_for_other_benefit)
                    && !seen_purge_keys.contains(&card_dedup_key)
                {
                    seen_purge_keys.push(card_dedup_key);
                    let mut ns = node.sim.clone();
                    if ns.purge_card(hi, db) {
                        let sc = ns.score(initial_hp, db);
                        let h = ns.state_hash();
                        if visited.get(&h).is_none_or(|&prev| sc > prev + 0.01) {
                            visited.insert(h, sc);
                            let mut stp = node.steps.clone();
                            stp.push(PlannedStep {
                                step_num: stp.len() + 1,
                                label: format!("Purge {cname} (+1E)"),
                                detail: format!("{}E | Threat {}", ns.energy, ns.threat),
                                kind: StepKind::PurgeCard {
                                    hand_idx: c.orig_hand_idx.unwrap_or(hi),
                                    card_name: cname,
                                },
                                src_xy: c.orig_xy,
                                dst_xy: None,
                            });
                            next_layer.push(SearchNode { sim: ns, steps: stp });
                        }
                    }
                }
            }
        }

        next_layer.sort_by(|a, b| {
            b.sim
                .score(initial_hp, db)
                .partial_cmp(&a.sim.score(initial_hp, db))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        next_layer.truncate(beam_width);
        frontier = next_layer;
    }

    for node in frontier {
        if node.sim.all_enemies_dead() {
            let sc = node.sim.score(initial_hp, db);
            if best_lethal.as_ref().is_none_or(|b| sc > b.sim.score(initial_hp, db)) {
                best_lethal = Some(node);
            }
        } else {
            completed.push(node);
        }
    }

    completed.sort_by(|a, b| {
        b.sim
            .score(initial_hp, db)
            .partial_cmp(&a.sim.score(initial_hp, db))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    (best_lethal, completed)
}

/// Top-level Clairvoyant Multi-Turn Fight Solver entrypoint!
pub fn solve_fight(st: &LiveBattleState, db: &GameDb) -> FightPlan {
    let t0 = Instant::now();
    let deadline = t0 + std::time::Duration::from_millis(120);
    let mut nodes: usize = 0;
    let upcoming_draws = preview_upcoming_draws(st, db, 8);

    if !st.in_battle || st.enemies.is_empty() {
        return FightPlan {
            compute_us: t0.elapsed().as_micros(),
            nodes_evaluated: 0,
            is_lethal_this_turn: false,
            is_lethal_next_turn: false,
            projected_hp: st.hp,
            projected_threat_taken: 0,
            projected_kills: 0,
            projected_dmg_dealt: 0,
            steps: Vec::new(),
            next_turn_preview: Vec::new(),
            upcoming_draws,
        };
    }

    let start = SimFight::from_live(st, db);
    let init_hp = start.hp;
    let init_alive = start.alive_enemies_count();

    // Stage 1: Full Turn-0 search (finds Turn-0 Lethal immediately + top end-of-turn candidates)
    let (lethal0, end0_raw) = search_turn(start.clone(), db, 120, 12, init_hp, deadline, &mut nodes);

    if let Some(win) = lethal0 {
        return FightPlan {
            compute_us: t0.elapsed().as_micros(),
            nodes_evaluated: nodes,
            is_lethal_this_turn: true,
            is_lethal_next_turn: false,
            projected_hp: win.sim.hp,
            projected_threat_taken: 0,
            projected_kills: init_alive,
            projected_dmg_dealt: win.sim.dmg_dealt_total,
            steps: win.steps,
            next_turn_preview: vec!["ALL ENEMIES DEFEATED!".to_string()],
            upcoming_draws,
        };
    }

    // Deduplicate Turn-0 end candidates by state_hash so Stage 2 evaluates diverse lines!
    let mut seen_end0 = std::collections::HashSet::with_capacity(32);
    let mut end0_candidates = Vec::with_capacity(16);
    for cand in end0_raw {
        if seen_end0.insert(cand.sim.state_hash()) {
            end0_candidates.push(cand);
            if end0_candidates.len() >= 16 {
                break;
            }
        }
    }

    // Stage 2: Clairvoyant Turn-1 lookahead (exact deck + WELL512a reshuffle) + Turn-2 survival check!
    let mut best_total_score = -1e12f64;
    let mut best_turn0: Option<SearchNode> = None;
    let mut best_turn1_preview: Vec<String> = Vec::new();
    let mut best_lethal1 = false;
    let mut best_threat_taken0 = 0;

    for cand in end0_candidates {
        let mut t1_start = cand.sim.clone();
        let taken0 = t1_start.end_turn_and_advance(db);
        if t1_start.hp <= 0 {
            let sc = -250_000.0 + (t1_start.dmg_dealt_total as f64);
            if sc > best_total_score {
                best_total_score = sc;
                best_turn0 = Some(cand);
                best_turn1_preview.clear();
                best_lethal1 = false;
                best_threat_taken0 = taken0;
            }
            continue;
        }
        if t1_start.all_enemies_dead() {
            let sc = 240_000.0 + (t1_start.hp as f64) * 150.0 - (t1_start.potions_used as f64) * 95.0;
            if sc > best_total_score {
                best_total_score = sc;
                best_turn0 = Some(cand);
                best_turn1_preview = vec!["Bleed/Future Strike/Echo Wall finishes fight!".to_string()];
                best_lethal1 = true;
                best_threat_taken0 = taken0;
            }
            continue;
        }

        let t1_deadline = deadline.max(Instant::now() + std::time::Duration::from_millis(8));
        let (lethal1, end1) = search_turn(t1_start, db, 24, 8, init_hp, t1_deadline, &mut nodes);
        let (t1_score, preview, is_l1) = if let Some(l1) = lethal1 {
            let sc = l1.sim.score(init_hp, db) - 5000.0;
            let pv = l1.steps.iter().take(4).map(|s| s.label.clone()).collect();
            (sc, pv, true)
        } else if let Some(b1) = end1.first() {
            let mut t2 = b1.sim.clone();
            let _taken1 = t2.end_turn_and_advance(db);
            let sc = b1.sim.score(init_hp, db) * 0.65 + t2.score(init_hp, db) * 0.35;
            let pv = b1.steps.iter().take(4).map(|s| s.label.clone()).collect();
            (sc, pv, false)
        } else {
            (-180_000.0, Vec::new(), false)
        };

        if t1_score > best_total_score {
            best_total_score = t1_score;
            best_turn0 = Some(cand);
            best_turn1_preview = preview;
            best_lethal1 = is_l1;
            best_threat_taken0 = taken0;
        }
    }

    if let Some(mut best) = best_turn0 {
        let kills = init_alive.saturating_sub(best.sim.alive_enemies_count());
        let proj_hp = (best.sim.hp - best_threat_taken0).max(0);
        best.steps.push(PlannedStep {
            step_num: best.steps.len() + 1,
            label: "End Turn".to_string(),
            detail: format!("Take {} dmg -> {}/{} HP", best_threat_taken0, proj_hp, best.sim.max_hp),
            kind: StepKind::EndTurn,
            src_xy: None,
            dst_xy: None,
        });
        FightPlan {
            compute_us: t0.elapsed().as_micros(),
            nodes_evaluated: nodes,
            is_lethal_this_turn: false,
            is_lethal_next_turn: best_lethal1,
            projected_hp: proj_hp,
            projected_threat_taken: best_threat_taken0,
            projected_kills: kills,
            projected_dmg_dealt: best.sim.dmg_dealt_total,
            steps: best.steps,
            next_turn_preview: best_turn1_preview,
            upcoming_draws,
        }
    } else {
        FightPlan {
            compute_us: t0.elapsed().as_micros(),
            nodes_evaluated: nodes,
            is_lethal_this_turn: false,
            is_lethal_next_turn: false,
            projected_hp: st.hp,
            projected_threat_taken: st.threat,
            projected_kills: 0,
            projected_dmg_dealt: 0,
            steps: Vec::new(),
            next_turn_preview: Vec::new(),
            upcoming_draws,
        }
    }
}

/// Public helper to socket `stone_id` onto an unstoned card code (`NNN[u]` -> `NNN[u]{stone_id}`).
pub fn socket_stone_code(code: &str, stone_id: &str) -> Option<String> {
    SimFight::socket_void_stone_on_code(code, stone_id)
}

/// Fast 2-turn Common-Random-Numbers Monte-Carlo combat evaluation of a candidate Battle Deck
/// against `enemies`, using the exact `SimFight` combat engine (all 5 classes, relics, spells,
/// potions, void stones, zeals, enemy passives, and Instability modifiers).
///
/// Returns `(avg_combat_score, avg_hp_after_2_turns, lethal_2t_pct)`.
pub fn evaluate_prefight_deck_mc(
    base_state: &LiveBattleState,
    deck_codes: &[String],
    enemies: &[LiveEnemy],
    db: &GameDb,
    num_trials: usize,
) -> (f64, f64, f64) {
    if deck_codes.is_empty() || enemies.is_empty() || num_trials == 0 {
        return (0.0, base_state.hp as f64, 0.0);
    }

    let mut template = base_state.clone();
    template.in_battle = true;
    template.battle_round = 1;
    template.energy = template.max_energy.max(3);
    template.threat = 0;
    template.hand.clear();
    template.discard.clear();
    template.expel.clear();
    template.enemies = enemies.to_vec();
    template.deck = deck_codes.to_vec();

    let mut total_score = 0.0;
    let mut total_hp = 0.0;
    let mut lethals = 0usize;
    let initial_hp = template.hp.max(1);

    for trial in 0..num_trials {
        let seed = 0x51A7_9E3Du32.wrapping_add((trial as u32).wrapping_mul(0x9E37_79B9));
        let mut rng = Well512::from_seed(seed);
        let mut shuffled = deck_codes.to_vec();
        rng.rig_and_shuffle(&mut shuffled, |code| {
            let p = parse_card_code(code);
            db.lookup_card(code).map(|(_, v)| v.rigged).unwrap_or(false)
                || p.void_stone
                    .as_ref()
                    .and_then(|sid| db.void_stones.get(sid))
                    .map(|s| s.rigged)
                    .unwrap_or(false)
        });

        let mut sim = SimFight::from_live(&template, db);
        sim.rng = rng;
        sim.deck = shuffled;
        sim.foreseen_deck = vec![false; sim.deck.len()];
        sim.hand.clear();
        let draw_n = sim.draw_per_turn.clamp(1, 10);
        sim.draw_cards(draw_n, db);

        let mut nodes = 0usize;
        let dl1 = Instant::now() + Duration::from_micros(420);
        let (lethal1, cand1) = search_turn(sim.clone(), db, 6, 4, initial_hp, dl1, &mut nodes);
        if let Some(l1) = lethal1 {
            total_score += l1.sim.score(initial_hp, db) + 35_000.0;
            total_hp += l1.sim.hp as f64;
            lethals += 1;
            continue;
        }
        let mut t1_best = cand1.into_iter().next().map(|n| n.sim).unwrap_or(sim);
        t1_best.end_turn_and_advance(db);
        if t1_best.all_enemies_dead() {
            total_score += t1_best.score(initial_hp, db) + 25_000.0;
            total_hp += t1_best.hp as f64;
            lethals += 1;
            continue;
        }
        if t1_best.hp <= 0 {
            total_score += t1_best.score(initial_hp, db);
            continue;
        }

        let dl2 = Instant::now() + Duration::from_micros(320);
        let (lethal2, cand2) = search_turn(t1_best.clone(), db, 5, 3, initial_hp, dl2, &mut nodes);
        if let Some(l2) = lethal2 {
            total_score += l2.sim.score(initial_hp, db) + 15_000.0;
            total_hp += l2.sim.hp as f64;
            lethals += 1;
        } else {
            let mut t2_best = cand2.into_iter().next().map(|n| n.sim).unwrap_or(t1_best);
            t2_best.end_turn_and_advance(db);
            total_score += t2_best.score(initial_hp, db);
            total_hp += t2_best.hp.max(0) as f64;
            if t2_best.all_enemies_dead() {
                lethals += 1;
            }
        }
    }

    let n = num_trials as f64;
    (total_score / n, total_hp / n, (lethals as f64) * 100.0 / n)
}

/// Build a realistic sample Vault of the Void fight (Hidden class vs Dark Acolyte + Throatcutter) for tests & `--bench`.
pub fn sample_battle_state(db: &GameDb) -> LiveBattleState {
    let rng = Well512::from_seed(854_929_786);
    let mk_card = |code: &str, idx: usize| {
        let p = parse_card_code(code);
        LiveCard {
            code: code.to_string(),
            id: p.id.clone(),
            name: db.card_name(code),
            upgraded: p.upgraded,
            void_stone: p.void_stone,
            purgeable: true,
            x: 560.0 + (idx as f32) * 165.0,
            y: 910.0,
            inst_id: 200000 + idx as i32,
            ..Default::default()
        }
    };
    LiveBattleState {
        in_battle: true,
        room_name: "rm_battle".to_string(),
        player_class: "hidden".to_string(),
        floor: 1,
        battle_round: 2,
        hp: 34,
        max_hp: 40,
        energy: 3,
        max_energy: 3,
        threat: 11,
        combo: 1,
        combo_max: 2,
        draw_per_turn: 5,
        hand_limit: 9,
        hand: vec![
            mk_card("001[1]", 0), // Slash+ (9 dmg, Swift -> triggers 2x with Combo 1!)
            mk_card("002[0]", 1), // Smash (2E, 16 dmg, Rage 50%)
            mk_card("004[0]", 2), // Concentrate (1E -> +2E)
            mk_card("005[0]", 3), // Time to Maim (1E, Block 6 if no Rage, Rage 50%)
            mk_card("001[0]", 4), // Slash (1E, 6 dmg, Swift)
        ],
        deck: vec![
            "001[1]".into(),
            "005[1]".into(),
            "002[1]".into(),
            "004[1]".into(),
        ],
        discard: vec![
            "006[0]".into(),
            "001[0]".into(),
            "005[0]".into(),
            "002[0]".into(),
            "004[0]".into(),
        ],
        enemies: vec![
            LiveEnemy {
                inst_id: 300001,
                name: "Dark Acolyte".into(),
                hp: 26,
                max_hp: 26,
                ap: 5,
                frenzy: 1,
                intent_type: "attack".into(),
                intent_dmg: 5,
                x: 1120.0,
                y: 470.0,
                ..Default::default()
            },
            LiveEnemy {
                inst_id: 300002,
                name: "Throatcutter".into(),
                hp: 15,
                max_hp: 15,
                ap: 4,
                frenzy: 2,
                intent_type: "attack".into(),
                intent_dmg: 8,
                x: 1410.0,
                y: 470.0,
                ..Default::default()
            },
        ],
        spells: vec![LiveSpell {
            id: "001".into(),
            name: db.spells.get("001").map(|s| s.name.clone()).unwrap_or_else(|| "Spell".into()),
            ready: true,
            x: 240.0,
            y: 780.0,
            ..Default::default()
        }],
        potions: vec![LivePotion {
            id: "001".into(),
            name: db.potions.get("001").map(|p| p.name.clone()).unwrap_or_else(|| "Rage Potion".into()),
            ready: true,
            x: 160.0,
            y: 260.0,
        }],
        well_state: rng.state,
        well_index: rng.index,
        well_seed: 854_929_786,
        screen_w: 1920.0,
        screen_h: 1080.0,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gamedata::DEFAULT_GAME_DIR;
    use crate::mem::{LiveArtifact, LiveBuff, LivePet, LiveZeal};
    use std::path::Path;

    fn mk_card(db: &GameDb, code: &str, idx: usize) -> LiveCard {
        let p = parse_card_code(code);
        LiveCard {
            code: code.to_string(),
            id: p.id.clone(),
            name: db.card_name(code),
            upgraded: p.upgraded,
            void_stone: p.void_stone,
            purgeable: true,
            x: 500.0 + idx as f32 * 140.0,
            y: 900.0,
            inst_id: 210000 + idx as i32,
            ..Default::default()
        }
    }

    #[test]
    fn finds_exact_turn0_lethal_using_spell_combo_rage_and_purge() {
        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");
        let st = sample_battle_state(&db);
        let plan = solve_fight(&st, &db);
        assert!(
            plan.is_lethal_this_turn,
            "Expected Turn-0 Lethal line! Got steps: {:?}, dmg={}",
            plan.steps.iter().map(|s| &s.label).collect::<Vec<_>>(),
            plan.projected_dmg_dealt
        );
        assert_eq!(plan.projected_hp, 34, "Turn-0 Lethal takes 0 Threat damage!");
        assert!(plan.upcoming_draws.len() == 8);
        assert!(plan.upcoming_draws[4].after_shuffle, "5th draw crosses WELL512a reshuffle!");
    }

    #[test]
    fn multi_turn_clairvoyant_blocks_threat_and_plans_turn1_lethal() {
        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");
        let mut st = sample_battle_state(&db);
        st.enemies[0].hp = 55;
        st.enemies[0].max_hp = 55;
        st.enemies[1].hp = 35;
        st.enemies[1].max_hp = 35;
        st.potions.clear();
        let plan = solve_fight(&st, &db);
        assert!(!plan.is_lethal_this_turn);
        assert!(!plan.steps.is_empty());
        assert!(plan.projected_hp > 20, "Should block Threat and preserve HP, got {}", plan.projected_hp);
        assert!(!plan.next_turn_preview.is_empty(), "Should produce clairvoyant Turn+1 preview!");
    }

    #[test]
    fn weaver_pets_and_infest_find_lethal_with_pet_actions() {
        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");
        let mut st = sample_battle_state(&db);
        st.player_class = "weaver".into();
        st.spells.clear();
        st.potions.clear();
        st.threat = 0;
        st.energy = 2;
        st.hand = vec![
            mk_card(&db, "604[0]", 0), // Block 4 + Buff Pet AP +1 + Rebound
            mk_card(&db, "627[0]", 1), // 7 dmg + Infest 14 (block 7)
        ];
        st.pets = vec![LivePet {
            slot: 0,
            card_code: "603[0]".into(),
            card_id: "603".into(),
            name: db.card_name("603[0]"),
            ap: 8,
            base_ap: 4,
            actions_left: 1,
            max_actions: 1,
            x: 380.0,
            y: 620.0,
        }];
        st.enemies = vec![LiveEnemy {
            inst_id: 300010,
            name: "Void Stalker".into(),
            hp: 16, // 7 dmg (627) + 9 dmg (buffed pet 8+1) = 16 exact lethal!
            max_hp: 16,
            ap: 6,
            frenzy: 1,
            intent_type: "attack".into(),
            intent_dmg: 6,
            x: 1200.0,
            y: 470.0,
            ..Default::default()
        }];
        let plan = solve_fight(&st, &db);
        assert!(
            plan.is_lethal_this_turn,
            "Weaver should buff pet (+1 AP -> 9) + Pet Attack + 627 for exact 16 lethal! Got {:?}",
            plan.steps.iter().map(|s| &s.label).collect::<Vec<_>>()
        );
        assert!(
            plan.steps.iter().any(|s| matches!(s.kind, StepKind::PetAction { .. })),
            "Expected a PetAction step in Weaver lethal plan!"
        );
    }

    #[test]
    fn buffs_and_artifacts_hooks_trigger_accurately() {
        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");
        let mut st = sample_battle_state(&db);
        st.spells.clear();
        st.potions.clear();
        st.threat = 8;
        st.energy = 1;
        // Buff 007: on_card_post_play -> gain `counter` block whenever an Attack is played!
        st.buffs = vec![LiveBuff { id: "007".into(), counter: 8, ready: true, extra: String::new(), extra_vals: Vec::new() }];
        st.hand = vec![mk_card(&db, "001[0]", 0)]; // 1E Attack Slash (6 dmg)
        st.enemies = vec![LiveEnemy {
            inst_id: 300011,
            name: "Target".into(),
            hp: 50,
            max_hp: 50,
            ap: 3,
            frenzy: 1,
            intent_type: "attack".into(),
            intent_dmg: 3,
            ..Default::default()
        }];
        let mut sim = SimFight::from_live(&st, &db);
        assert!(sim.play_card(0, Some(0), &db));
        assert_eq!(sim.threat, 0, "Buff 007 should grant 8 Block on attack play, clearing all 8 Threat!");
    }

    #[test]
    fn enemy_passives_taunt_ignite_bloated_and_blessed_plating_enforced() {
        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");
        let mut st = sample_battle_state(&db);
        st.spells.clear();
        st.potions.clear();
        st.threat = 0;
        st.energy = 2;
        st.hand = vec![mk_card(&db, "001[0]", 0)];
        st.enemies = vec![
            LiveEnemy {
                inst_id: 1,
                name: "Scapegoat".into(),
                hp: 20,
                max_hp: 20,
                ap: 3,
                frenzy: 1,
                taunt: 2,
                passive: "scapegoat".into(),
                passive_val: 2,
                intent_type: "attack".into(),
                ..Default::default()
            },
            LiveEnemy {
                inst_id: 2,
                name: "Ignite Imp".into(),
                hp: 5,
                max_hp: 5,
                ap: 3,
                frenzy: 1,
                passive: "ignite".into(),
                passive_val: 4,
                intent_type: "attack".into(),
                ..Default::default()
            },
        ];
        let sim = SimFight::from_live(&st, &db);
        // Must ONLY allow targeting enemy 0 because it has Taunt!
        assert_eq!(sim.legal_attack_targets(), vec![0]);

        // Test Ignite passive dealing +4 Threat when attacked
        let mut sim2 = sim.clone();
        sim2.enemies[0].taunt = 0;
        sim2.play_card(0, Some(1), &db);
        assert_eq!(sim2.threat, 4, "Ignite passive must add 4 Threat when targeted by an attack!");
    }

    #[test]
    fn x_cost_and_tempest_zeal_triggers_work() {
        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");
        let mut st = sample_battle_state(&db);
        st.player_class = "tempest".into();
        st.spells.clear();
        st.potions.clear();
        st.energy = 3;
        st.threat = 10;
        // Zeal 001: block 2, Zeal 002: +1 energy, Zeal 003: 3 AOE dmg
        st.zeals = vec![
            LiveZeal { id: "001".into(), threshold: 3, triggered: false },
            LiveZeal { id: "002".into(), threshold: 5, triggered: false },
            LiveZeal { id: "003".into(), threshold: 7, triggered: false },
        ];
        // Card 021 is X-cost (spends all 3E -> adds x_cost + 2 = 5 Shivs to hand!)
        st.hand = vec![mk_card(&db, "021[0]", 0)];
        let mut sim = SimFight::from_live(&st, &db);
        assert!(sim.play_card(0, None, &db));
        assert_eq!(sim.energy, 0, "X-cost card 021 should spend all 3 energy!");
        assert_eq!(sim.hand.len(), 5, "X-cost card 021 with 3E spent should add 3+2=5 cards to hand!");

        // Trigger Zeal thresholds via ZealInc (card 021 already gave +3 Zeal from spending 3E!)
        let mut zctx = ExecCtx::default();
        sim.exec_op(&ScriptOp::ZealInc(ValExpr::Const(4.0)), &mut zctx, &OwnerKind::None, &db);
        assert_eq!(sim.zeal, 7);
        assert!(sim.zeals.iter().all(|z| z.triggered), "Reaching Zeal 7 should trigger thresholds 3, 5, and 7!");
        assert_eq!(sim.energy, 1, "Zeal 002 should have granted +1 energy!");
        assert_eq!(sim.threat, 8, "Zeal 001 should have blocked 2 of the 10 Threat!");
    }

    #[test]
    fn artifact_on_card_post_play_and_enlightened_zen_work() {
        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");
        let mut st = sample_battle_state(&db);
        st.player_class = "enlightened".into();
        st.spells.clear();
        st.potions.clear();
        st.energy = 3;
        st.threat = 0;
        st.artifacts = vec![LiveArtifact { id: "100".into(), counter: 0, ready: true, extra: String::new(), extra_vals: Vec::new() }];
        st.hand = vec![
            mk_card(&db, "234[0]", 0), // Echo Wall 1 + Chain 1
            mk_card(&db, "234[0]", 1),
            mk_card(&db, "234[0]", 2),
        ];
        let mut sim = SimFight::from_live(&st, &db);
        assert!(sim.play_card(0, None, &db));
        assert!(sim.play_card(0, None, &db));
        assert!(sim.play_card(0, None, &db));
        assert_eq!(sim.echo_wall, 3);
        assert!(sim.zen, "3 chained Abilities should enter Zen!");
    }

    #[test]
    fn inclusive_conditions_time_to_maim_and_hold_firm_work_on_boundaries() {
        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");
        let mut st = sample_battle_state(&db);
        st.spells.clear();
        st.potions.clear();
        st.rage = 0;
        st.threat = 11;
        st.energy = 3;
        // Card 005 Time to Maim: block 6 if rage_less: 0 (i.e. rage <= 0!), then Rage +50%
        // Card 410 Hold Firm: on_pre_play trigger_increase: 1 if threat_more: 12 (i.e. threat >= 12!)
        st.hand = vec![mk_card(&db, "005[0]", 0), mk_card(&db, "410[0]", 1)];
        let mut sim = SimFight::from_live(&st, &db);
        assert!(sim.play_card(0, None, &db));
        assert_eq!(sim.threat, 5, "Time to Maim at rage=0 MUST block 6 Threat (11 -> 5)!");
        assert_eq!(sim.rage, 50);

        // Hold Firm at exact boundary threat = 12 must double-trigger (2 * 11 = 22 block -> 0 threat)
        sim.threat = 12;
        sim.energy = 2;
        assert!(sim.play_card(0, None, &db));
        assert_eq!(sim.threat, 0, "Hold Firm at exact threat=12 must double-trigger!");
        // Hold Firm also applies Tempo +1 via buff 347 (affects next card only!)
        assert!(sim.has_buff("347"), "Hold Firm Tempo +1 should add buff 347");
    }

    #[test]
    fn ceil_rounding_for_rage_vulnerable_weak_and_fractional_arithmetic() {
        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");
        let mut st = sample_battle_state(&db);
        st.spells.clear();
        st.potions.clear();
        st.combo = 0;
        st.rage = 50;
        st.energy = 5;
        st.corruption = 7;
        st.soultithe = 7;
        st.enemies = vec![LiveEnemy {
            inst_id: 1,
            name: "Dummy".into(),
            hp: 200,
            max_hp: 200,
            ap: 5,
            frenzy: 1,
            weak: 1,
            vulnerable: 1,
            bleed: 5,
            intent_type: "attack".into(),
            ..Default::default()
        }];
        // 001[1] Slash+ = 9 dmg -> *1.5 Rage = ceil(13.5)=14 -> *1.5 Vuln = ceil(21.0)=21!
        // 086[0] Deep Cuts = bleed_increase: bleed * 0.5 -> ceil(5 * 0.5) = +3 bleed -> 8 bleed!
        // 151[0] Grasp = 9 dmg + soultithe 1 + threshold 7 (soultithe>=7) damage: ceil(corruption*0.25)
        st.hand = vec![mk_card(&db, "001[1]", 0), mk_card(&db, "086[0]", 1), mk_card(&db, "151[0]", 2)];
        let mut sim = SimFight::from_live(&st, &db);
        assert!(sim.play_card(0, Some(0), &db));
        assert_eq!(sim.enemies[0].hp, 200 - 21, "9 * 1.5 Rage = ceil(13.5)=14, *1.5 Vuln = 21");
        assert!(sim.play_card(0, Some(0), &db));
        assert_eq!(sim.enemies[0].bleed, 8, "Deep Cuts must add ceil(5 * 0.5)=3 Bleed (5 -> 8)");

        // Reset rage/vuln to verify Grasp Threshold (soultithe >= 7) + fractional 0.25x Corruption = ceil(8 * 0.25) = 2!
        sim.rage = 0;
        sim.enemies[0].vulnerable = 0;
        let hp_before = sim.enemies[0].hp;
        assert!(sim.play_card(0, Some(0), &db));
        // 9 dmg + soultithe_inc 1 (corruption becomes 8, soultithe 8 >= 7) + ceil(8 * 0.25) = 2 -> total 11 dmg
        assert_eq!(hp_before - sim.enemies[0].hp, 11, "Grasp should deal 9 + ceil(8*0.25)=2 = 11 dmg!");

        // Enemy Weak AP rounding: ap=5 * 0.75 = 3.75 -> ceil = 4 Threat on enemy attack!
        sim.threat = 0;
        sim.soultithe = 0;
        sim.end_turn_and_advance(&db);
        assert_eq!(sim.threat, 4, "Weak enemy with AP=5 must inflict ceil(5*0.75)=4 Threat!");
    }

    #[test]
    fn energy_carryover_overcharge_stun_and_no_double_counting_with_buffs_022_026() {
        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");
        let mut st = sample_battle_state(&db);
        st.spells.clear();
        st.potions.clear();
        st.threat = 0;
        st.energy = 1;
        st.max_energy = 3;
        st.overcharge = 2;
        st.confuse = 1;
        st.stun = 1;
        // Include BOTH live RAM buff "022" (Overcharge) and "026" (Confusion) to ensure zero double-counting!
        st.buffs = vec![
            LiveBuff { id: "022".into(), counter: 2, ready: true, extra: String::new(), extra_vals: Vec::new() },
            LiveBuff { id: "026".into(), counter: 1, ready: true, extra: String::new(), extra_vals: Vec::new() },
        ];
        st.hand = vec![mk_card(&db, "001[0]", 0)]; // Base 1E Slash
        st.enemies[0].intent_type = "buff".into();
        st.enemies[1].hp = 0;
        let mut sim = SimFight::from_live(&st, &db);
        assert_eq!(sim.compute_max_energy(&db), 5, "max_energy 3 + overcharge 2 = 5 (no double-count with buff 022)");
        assert_eq!(sim.card_energy(&sim.hand[0], &db), 2, "1E Slash + 1 Confusion = 2E (no double-count with buff 026)");

        // End turn: energy carries over (1) + base gain (2) + overcharge (+1) - stun (1) = 3!
        sim.end_turn_and_advance(&db);
        assert_eq!(sim.energy, 3, "Carryover 1 + (2 + 1 OC - 1 Stun) = 3 Energy!");
        assert_eq!(sim.overcharge, 1, "Overcharge decays by 1 at turn start");
        assert_eq!(sim.stun, 0, "Stun clears at turn start");
        assert_eq!(sim.confuse, 0, "Confusion clears at end of turn");
    }

    #[test]
    fn death_strike_triggers_extra_attack_and_echo_wall_reflects_enemy_threat() {
        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");
        let mut st = sample_battle_state(&db);
        st.spells.clear();
        st.potions.clear();
        st.combo = 0;
        st.threat = 0;
        st.energy = 3;
        st.death_strike = 2;
        st.echo_wall = 2;
        st.enemies = vec![LiveEnemy {
            inst_id: 1,
            name: "Brute".into(),
            hp: 50,
            max_hp: 50,
            ap: 7,
            frenzy: 1,
            intent_type: "attack".into(),
            ..Default::default()
        }];
        st.hand = vec![mk_card(&db, "001[0]", 0)]; // 1E Slash (6 dmg)
        let mut sim = SimFight::from_live(&st, &db);
        assert!(sim.play_card(0, Some(0), &db));
        // 1E Attack spends 1 Death Strike to Trigger +1 -> 2 * 6 = 12 damage!
        assert_eq!(sim.death_strike, 1, "1E Attack spends 1 Death Strike");
        assert_eq!(sim.enemies[0].hp, 38, "Death Strike must Trigger +1 (2 * 6 = 12 dmg), NOT +5 flat!");

        // End turn: Brute attacks for 7 Threat; Echo Wall deals 7 dmg back to Brute and does NOT block Threat!
        sim.end_turn_and_advance(&db);
        assert_eq!(sim.threat, 7, "Echo Wall must NOT block Threat!");
        assert_eq!(sim.enemies[0].hp, 31, "Echo Wall must deal 7 damage back to attacking enemy (38 -> 31)!");
        assert_eq!(sim.echo_wall, 1, "Echo Wall decays by 1 at start of turn!");
    }

    #[test]
    fn cripple_fumble_fear_hex_burning_poison_and_purge_rules() {
        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");
        let mut st = sample_battle_state(&db);
        st.player_class = "daughter".into();
        st.spells.clear();
        st.potions.clear();
        st.threat = 0;
        st.energy = 2;
        st.burning = 3;
        st.poison = 2;
        st.hex = 1;
        st.cripple = 2;
        st.fumble = 1;
        st.fear = 1;
        st.draw_per_turn = 4;
        st.enemies[0].intent_type = "buff".into();
        st.enemies[1].hp = 0;
        st.hand = vec![mk_card(&db, "001[0]", 0), mk_card(&db, "004[0]", 1), mk_card(&db, "951[0]", 2)];
        st.deck = vec!["001[1]".into(), "002[0]".into(), "005[0]".into()];
        let mut sim = SimFight::from_live(&st, &db);

        // Unplayable affliction 951 cannot be played OR purged!
        assert!(!sim.card_purgeable(&sim.hand[2], &db), "Affliction 951 must not be purgeable");
        assert!(!sim.play_card(2, None, &db), "Unplayable 951 must not be playable");

        // Purge card 1: Daughter gains +1 Corruption AND Burning decreases by 1!
        assert!(sim.purge_card(1, &db));
        assert_eq!(sim.corruption, 1, "Daughter gains +1 Corruption on Purge");
        assert_eq!(sim.burning, 2, "Purging any card reduces Burning by 1 (3 -> 2)");

        // Hex cancels next card play (sends Slash to discard without dealing damage or spending energy!)
        let ehp = sim.enemies[0].hp;
        let energy_before = sim.energy;
        assert!(sim.play_card(0, Some(0), &db));
        assert_eq!(sim.hex, 0);
        assert_eq!(sim.enemies[0].hp, ehp, "Hexed card must NOT execute on_play");
        assert_eq!(sim.energy, energy_before, "Hexed card must NOT spend energy");

        // End turn:
        // - Poison decrements by 1 at end of turn (2 -> 1), then triggers as 1 Threat at start of turn
        // - Burning (2) triggers as 2 Threat at start of turn (total 3 Threat, 0 HP lost on Turn 0!)
        // - Scrap card 951 is discarded at end of enemy turn!
        // - Cripple (2) reduces draw from 4 -> 2, then clears!
        // - Fumble (1) turns 1st drawn card (001[1]) into Volatile copy & puts original into discard!
        // - Fear (1) discards 1 card after drawing, then clears!
        let taken = sim.end_turn_and_advance(&db);
        assert_eq!(taken, 0, "Burning/Poison must NOT hit HP at end of Turn 0; they add Threat at start of Turn 1!");
        assert_eq!(sim.threat, 3, "Start-of-turn Threat = Burning(2) + Poison(1) = 3!");
        assert_eq!(sim.cripple, 0);
        assert_eq!(sim.fumble, 0);
        assert_eq!(sim.fear, 0);
        // Drew 2 (4 - 2 cripple), Fear discarded 1 -> 1 card left in hand!
        assert_eq!(sim.hand.len(), 1, "Draw 4-2=2, Fear discards 1 -> 1 card in hand!");
    }

    #[test]
    fn congeal_amplify_tranquilize_fatigue_evasive_and_minion_rules() {
        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");
        let mut st = sample_battle_state(&db);
        st.spells.clear();
        st.potions.clear();
        st.threat = 4;
        st.energy = 5;
        st.enemies = vec![
            LiveEnemy {
                inst_id: 1,
                name: "Boss".into(),
                hp: 80,
                max_hp: 80,
                congeal: 1,
                amplify: 1,
                tranquilize: 1,
                fatigue: 2,
                evasive: 1,
                minion: false,
                intent_type: "buff".into(),
                ..Default::default()
            },
            LiveEnemy {
                inst_id: 2,
                name: "Minion".into(),
                hp: 20,
                max_hp: 20,
                minion: true,
                intent_type: "buff".into(),
                ..Default::default()
            },
        ];
        let mut sim = SimFight::from_live(&st, &db);

        // Evasive excludes Boss from attack targets while non-evasive Minion is alive!
        assert_eq!(sim.legal_attack_targets(), vec![1], "Evasive Boss cannot be targeted while Minion is non-evasive");

        // Excess Block: apply 10 Block vs 4 Threat -> 6 excess -> Boss gets +6 Bleed, +6 Shock, +(6+2 Fatigue)=8 Shii!
        sim.apply_block(10, true, false, 0, &db);
        assert_eq!(sim.threat, 0);
        assert_eq!(sim.enemies[0].bleed, 6, "Congeal converts 6 excess Block into 6 Bleed");
        assert_eq!(sim.enemies[0].shock, 6, "Amplify converts 6 excess Block into 6 Shock");
        assert_eq!(sim.enemies[0].shii, 8, "Tranquilize converts 6 excess Block + 2 Fatigue into 8 Shii");

        // Future Strike with Fatigue=2: card 250[0] (Future Strike 5, times 1) applies 1+2 = 3 times = 15!
        sim.hand = vec![SimCard::from_code("250[0]".into(), &db)];
        assert!(sim.play_card(0, Some(0), &db));
        assert_eq!(sim.enemies[0].future_strike, 15, "Fatigue 2 scales Future Strike (5 x 1) -> 5 x 3 = 15!");

        // Minion rule: killing non-minion Boss wins fight even while Minion is alive!
        sim.enemies[0].hp = 0;
        assert!(sim.all_enemies_dead(), "Fight ends as soon as all non-minion enemies are dead!");
    }

    #[test]
    fn combo_persists_balanced_swift_keeps_combo_and_void_stone_triggers_with_inert() {
        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");
        let mut st = sample_battle_state(&db);
        st.spells.clear();
        st.potions.clear();
        st.combo = 2;
        st.threat = 20;
        st.energy = 3;
        st.enemies[0].intent_type = "buff".into();
        st.enemies[1].hp = 0;
        // 041[0]13 = Balanced+Swift Attack (3 dmg) with Stone 13 (Block 4, NOT inert) -> triggers 3x: 9 dmg + 12 Block, combo stays 2!
        // 048[0]13 = Balanced+Swift+Inert Ability (Block 3) with Stone 13 (Block 4) -> triggers 3x Block 3 (=9), Stone triggers ONLY 1x (=4) because card is Inert!
        st.hand = vec![mk_card(&db, "041[0]13", 0), mk_card(&db, "048[0]13", 1)];
        let mut sim = SimFight::from_live(&st, &db);
        let hp0 = sim.enemies[0].hp;
        assert!(sim.play_card(0, Some(0), &db));
        assert_eq!(sim.combo, 2, "Balanced Swift must NOT reset Combo!");
        assert_eq!(hp0 - sim.enemies[0].hp, 9, "Swift with Combo 2 triggers 3x (3 * 3 = 9 dmg)");
        assert_eq!(sim.threat, 8, "Non-inert Void Stone 13 triggers 3x (3 * 4 = 12 Block, 20 -> 8)");

        sim.threat = 20;
        assert!(sim.play_card(0, None, &db));
        assert_eq!(sim.threat, 7, "Inert card 048 triggers Block 3x3=9 + Void Stone 1x4=4 = 13 Block (20 -> 7)!");

        // Combo persists across turns!
        sim.end_turn_and_advance(&db);
        assert_eq!(sim.combo, 2, "Combo MUST persist across turns!");
    }

    #[test]
    fn foresight_vision_clone_clot_discharge_and_tempo_rules() {
        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");
        let mut st = sample_battle_state(&db);
        st.spells.clear();
        st.potions.clear();
        st.energy = 5;
        st.threat = 10;
        st.overcharge = 2;
        st.enemies[0].bleed = 3;
        st.enemies[0].hp = 100;
        st.enemies[0].max_hp = 100;
        st.enemies[1].hp = 0;
        st.discard = vec!["002[1]".into()]; // Smash+ in discard
        st.deck = vec!["001[0]".into()];
        // 197[0]: draw 1, discard 1, clone (copy goes to DISCARD, not hand!)
        // 219[0]: vision 2 (moves from DISCARD to top of DECK!) + delay_block 10
        // 298[0]: Clot 2 (consumes 2 Bleed -> +5 dmg!)
        // 365[0]: Discharge 1 (consumes 1 Overcharge -> +3 AOE Shock!)
        let mut foreseen_smash = mk_card(&db, "002[0]", 0);
        foreseen_smash.foreseen = true;
        st.hand = vec![
            foreseen_smash,
            mk_card(&db, "219[0]", 1),
            mk_card(&db, "298[0]", 2),
            mk_card(&db, "365[0]", 3),
        ];
        let mut sim = SimFight::from_live(&st, &db);

        // Foresight reduces Smash cost from 2 -> 0!
        assert_eq!(sim.card_energy(&sim.hand[0], &db), 0, "Foreseen card must cost 0E!");
        // Vision moves Smash+ from DISCARD to top of DECK!
        assert!(sim.play_card(1, None, &db));
        assert_eq!(sim.deck.first().map(|s| s.as_str()), Some("002[1]"), "Vision must move card from Discard to top of Deck!");
        // Clot 2 consumes 2 Bleed (3 -> 1) and deals 8+5=13 dmg!
        sim.combo = 0;
        let hp_b = sim.enemies[0].hp;
        assert!(sim.play_card(1, Some(0), &db));
        assert_eq!(sim.enemies[0].bleed, 1, "Clot 2 must consume 2 Bleed (3 -> 1)!");
        assert_eq!(hp_b - sim.enemies[0].hp, 13, "Clot 2 must deal 8 + 5 = 13 dmg!");
        // Discharge 1 consumes 1 Overcharge (2 -> 1) and applies 3 Shock!
        assert!(sim.play_card(1, None, &db));
        assert_eq!(sim.overcharge, 1, "Discharge 1 must consume 1 Overcharge (2 -> 1)!");
        assert_eq!(sim.enemies[0].shock, 3, "Discharge 1 must apply 3 Shock!");

        // Clone puts copy in Discard (NOT hand)!
        let mut cctx = ExecCtx { card_code: Some("001[1]".into()), ..Default::default() };
        let hand_before = sim.hand.len();
        sim.exec_op(&ScriptOp::CloneCard, &mut cctx, &OwnerKind::None, &db);
        assert_eq!(sim.hand.len(), hand_before, "Clone must NOT add to hand!");
        assert_eq!(sim.discard.last().map(|s| s.as_str()), Some("001[1]"), "Clone must add copy to Discard!");
    }

    #[test]
    fn weaver_sluggish_pet_passive_unravel_to_discard_infest_floor_scaling_and_battle_ready_items() {
        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");
        let mut st = sample_battle_state(&db);
        st.player_class = "weaver".into();
        st.floor = 2; // Floor 2 DOUBLES Infest countdown!
        st.spells.clear();
        st.potions.clear();
        st.threat = 10;
        st.energy = 6;
        // Item 135 (Sugar Rush): battle_ready=true, turn_ready=false -> triggers ONCE per battle (+2E on turn start), NEVER re-arms!
        st.artifacts = vec![LiveArtifact { id: "135".into(), counter: 0, ready: false, extra: String::new(), extra_vals: Vec::new() }];
        // 609[0] Sluggish pet (base AP 7, pet_passive on_weave buffs both itself and woven pet!)
        // 634[0] Pet (on_weave_self weaves spider v606[0], pet_passive on_weave grants Block 2 on spider!)
        // 627[0] Infest 14 -> doubled to 28 on Floor 2!
        st.hand = vec![mk_card(&db, "609[0]", 0), mk_card(&db, "634[0]", 1), mk_card(&db, "627[0]", 2)];
        st.enemies[0].hp = 100;
        st.enemies[0].max_hp = 100;
        st.enemies[0].intent_type = "buff".into();
        st.enemies[1].hp = 0;
        let mut sim = SimFight::from_live(&st, &db);

        assert!(sim.play_card(0, None, &db));
        assert_eq!(sim.pets[0].actions_left, 0, "Sluggish pet 609 must spawn with 0 actions!");
        assert!(sim.play_card(0, None, &db));
        // 634 woven -> 609 pet_passive gives +1 to 609 and +1 to 634; then 634 on_weave_self weaves spider v606[0] -> 634 pet_passive gives Block 2!
        assert!(sim.pets[0].ap >= 8, "609 pet_passive should trigger on weave, got ap={}", sim.pets[0].ap);
        assert_eq!(sim.threat, 8, "634 pet_passive should grant Block 2 when spider is woven (10 -> 8)!");

        // Infest on Floor 2 has doubled countdown (14 * 2 = 28)
        assert!(sim.play_card(0, Some(0), &db));
        assert_eq!(sim.enemies[0].infests[0].countdown, 28, "Floor 2 must double Infest countdown (14 -> 28)!");

        // Unravel sends pet to Discard!
        let disc_before = sim.discard.len();
        sim.unravel_pet_at(0, Some(0), 0, &db);
        assert_eq!(sim.discard.len(), disc_before + 1, "Unravel must send Pet to Discard pile!");

        // battle_ready item 135 (ready=false) must NOT re-arm on next turn!
        sim.end_turn_and_advance(&db);
        assert!(!sim.artifacts[0].ready, "battle_ready item 135 must NEVER re-arm at start of next turn!");
    }

    #[test]
    fn targeted_belt_potion_007_finds_lethal_in_search() {
        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");
        let mut st = sample_battle_state(&db);
        st.spells.clear();
        st.hand.clear();
        st.energy = 0;
        st.threat = 0;
        // Potion 007 (Exploding Bottle): belt_target=true -> Vuln 1 + 40 dmg (60 dmg with Vuln!)
        st.potions = vec![LivePotion { id: "007".into(), name: "Exploding Bottle".into(), ready: true, x: 160.0, y: 260.0 }];
        st.enemies = vec![LiveEnemy {
            inst_id: 1,
            name: "Golem".into(),
            hp: 55,
            max_hp: 55,
            ap: 10,
            frenzy: 1,
            intent_type: "attack".into(),
            ..Default::default()
        }];
        let plan = solve_fight(&st, &db);
        assert!(plan.is_lethal_this_turn, "Targeted belt potion 007 (Vuln 1 + 40*1.5=60 dmg) must find lethal!");
        assert!(matches!(plan.steps[0].kind, StepKind::UsePotion { target_enemy: Some(0), .. }));
    }

    #[test]
    fn enlightened_zen_reduces_card_cost_by_1_and_desync_skips_chain() {
        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");
        let mut st = sample_battle_state(&db);
        st.player_class = "enlightened".into();
        st.spells.clear();
        st.potions.clear();
        st.energy = 3;
        st.threat = 0;
        // 250[0] has desync: true -> must NOT start or break chain!
        // 001[0] Attack x3 -> enters Zen -> next 1E card costs 0E!
        st.hand = vec![
            mk_card(&db, "250[0]", 0),
            mk_card(&db, "001[0]", 1),
            mk_card(&db, "001[0]", 2),
            mk_card(&db, "001[0]", 3),
            mk_card(&db, "002[0]", 4), // 2E Smash -> costs 1E in Zen!
        ];
        st.enemies[0].hp = 100;
        st.enemies[0].max_hp = 100;
        let mut sim = SimFight::from_live(&st, &db);
        assert!(sim.play_card(0, Some(0), &db));
        assert_eq!(sim.chain_count, 0, "Desync card 250[0] must NOT advance Chain!");
        assert!(sim.play_card(0, Some(0), &db));
        assert!(sim.play_card(0, Some(0), &db));
        assert!(sim.play_card(0, Some(0), &db));
        assert!(sim.zen, "3 sequential Attacks must automatically enter Zen for Enlightened!");
        assert_eq!(sim.card_energy(&sim.hand[0], &db), 1, "2E Smash must cost 1E while in Zen!");
    }

    #[test]
    fn all_six_boss_and_mob_passives_plus_on_enemy_spawn_work() {
        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");

        // 1. Blightwort (`carnivorous`): consumes leftmost Gloomshroom, +1 Frenzy!
        let mut st = sample_battle_state(&db);
        st.spells.clear();
        st.potions.clear();
        st.threat = 0;
        st.enemies = vec![
            LiveEnemy {
                inst_id: 1,
                enemy_id: "gloomshroom".into(),
                name: "Gloomshroom".into(),
                hp: 10,
                max_hp: 10,
                ap: 2,
                frenzy: 1,
                intent_type: "buff".into(),
                ..Default::default()
            },
            LiveEnemy {
                inst_id: 2,
                enemy_id: "blightwort".into(),
                name: "Blightwort".into(),
                hp: 25,
                max_hp: 25,
                ap: 2,
                frenzy: 1,
                passive: "carnivorous".into(),
                intent_type: "attack".into(),
                ..Default::default()
            },
        ];
        let mut sim = SimFight::from_live(&st, &db);
        sim.end_turn_and_advance(&db);
        assert_eq!(sim.enemies[0].hp, 0, "Carnivorous Blightwort must consume leftmost Gloomshroom");
        assert_eq!(sim.enemies[1].frenzy, 2, "Carnivorous Blightwort must gain +1 Frenzy");

        // 2. Treasure Goblin (`loose_backpack`): damaging tracks essence_gained
        let mut st_gob = sample_battle_state(&db);
        st_gob.enemies = vec![LiveEnemy {
            inst_id: 1,
            enemy_id: "treasure_goblin".into(),
            name: "Treasure Goblin".into(),
            hp: 50,
            max_hp: 50,
            passive: "loose_backpack".into(),
            passive_val: 2,
            intent_type: "buff".into(),
            ..Default::default()
        }];
        let mut sim_gob = SimFight::from_live(&st_gob, &db);
        let mut dctx = ExecCtx::default();
        sim_gob.deal_damage_to_enemy(0, 10, false, true, false, false, &mut dctx, &db);
        assert_eq!(sim_gob.essence_gained, 20, "Loose Backpack grants essence proportional to damage dealt");

        // 3. Phobos (`carcinization`) + `on_enemy_spawn` (Item 530: Shock 5 on spawn) + `basophobia` (Fumble 2 when 2 minions exist)!
        let mut st_ph = sample_battle_state(&db);
        st_ph.spells.clear();
        st_ph.potions.clear();
        st_ph.threat = 0;
        st_ph.battle_round = 2;
        st_ph.artifacts = vec![LiveArtifact { id: "530".into(), ready: true, ..Default::default() }];
        st_ph.enemies = vec![LiveEnemy {
            inst_id: 1,
            enemy_id: "phobos".into(),
            name: "Phobos".into(),
            hp: 375,
            max_hp: 375,
            ap: 9,
            frenzy: 2,
            passive: "carcinization".into(),
            passive_val: 1,
            ability_queued: "manifest_fall".into(),
            intent_type: "attack".into(),
            ..Default::default()
        }];
        let mut sim_ph = SimFight::from_live(&st_ph, &db);
        sim_ph.end_turn_and_advance(&db);
        assert_eq!(sim_ph.enemies.len(), 2, "Carcinization must spawn correlating Basophobia minion!");
        assert_eq!(sim_ph.enemies[1].enemy_id, "basophobia");
        assert_eq!(sim_ph.enemies[1].max_hp, 42, "Basophobia HP scales by +20% * round 2 (30 * 1.4 = 42)");
        assert_eq!(sim_ph.enemies[1].shock, 5, "Item 530 on_enemy_spawn applies Shock 5 to spawned Basophobia!");
        assert_eq!(sim_ph.enemies[0].ap, 10, "Phobos Carcinization grants +1 AP after attack");

        // Now give Phobos 2 minions (including Basophobia) -> attacking triggers Basophobia Fumble 2!
        let mut st_ph2 = sample_battle_state(&db);
        st_ph2.spells.clear();
        st_ph2.potions.clear();
        st_ph2.threat = 0;
        st_ph2.enemies = vec![
            LiveEnemy {
                inst_id: 1,
                enemy_id: "phobos".into(),
                hp: 300,
                max_hp: 375,
                ap: 9,
                frenzy: 1,
                passive: "carcinization".into(),
                passive_val: 1,
                ability_queued: "manifest_spikes".into(),
                intent_type: "attack".into(),
                ..Default::default()
            },
            LiveEnemy {
                inst_id: 2,
                enemy_id: "basophobia".into(),
                hp: 30,
                max_hp: 30,
                minion: true,
                passive: "basophobia".into(),
                passive_val: 2,
                intent_type: "buff".into(),
                ..Default::default()
            },
            LiveEnemy {
                inst_id: 3,
                enemy_id: "aichmophobia".into(),
                hp: 30,
                max_hp: 30,
                minion: true,
                passive: "aichmophobia".into(),
                passive_val: 2,
                intent_type: "buff".into(),
                ..Default::default()
            },
        ];
        let mut sim_ph2 = SimFight::from_live(&st_ph2, &db);
        sim_ph2.hand.clear();
        sim_ph2.deck.clear();
        sim_ph2.discard.clear(); // avoid fumble being consumed by next-turn card draw so we observe exact fumble count
        sim_ph2.end_turn_and_advance(&db);
        assert_eq!(sim_ph2.fumble, 2, "Basophobia must apply Fumble 2 when Phobos attacks with 2 minions!");
        assert!(sim_ph2.enemies[0].ap >= 12, "Aichmophobia (+2 AP) + Carcinization (+1 AP) must boost Phobos AP!");

        // 4. Bruce (`fish_are_friends` / `encircle`): Vulnerable 2 + spawns 2 Ghostly Piranha firing `on_enemy_spawn`!
        let mut st_br = sample_battle_state(&db);
        st_br.spells.clear();
        st_br.potions.clear();
        st_br.threat = 0;
        st_br.artifacts = vec![LiveArtifact { id: "530".into(), ready: true, ..Default::default() }];
        st_br.enemies = vec![LiveEnemy {
            inst_id: 1,
            enemy_id: "bruce".into(),
            hp: 100,
            max_hp: 100,
            passive: "fish_are_friends".into(),
            ability_queued: "encircle".into(),
            intent_type: "debuff".into(),
            ..Default::default()
        }];
        let mut sim_br = SimFight::from_live(&st_br, &db);
        sim_br.end_turn_and_advance(&db);
        assert_eq!(sim_br.enemies.len(), 3, "Bruce Encircle must spawn 2 Ghostly Piranha minions!");
        assert_eq!(sim_br.enemies[1].enemy_id, "ghostly_piranha_bruce");
        assert_eq!(sim_br.enemies[1].shock, 5, "Item 530 on_enemy_spawn must apply Shock 5 to spawned Piranha!");
        assert_eq!(sim_br.vulnerable_player, 1, "Encircle applies Vulnerable 2, decaying by 1 on start of player turn -> 1!");

        // 5. Queen of Ages Weaver (`patience` / `snip_the_strings`): Unravels all but 1 Pet!
        let mut st_q = sample_battle_state(&db);
        st_q.spells.clear();
        st_q.potions.clear();
        st_q.threat = 0;
        st_q.pets = vec![
            LivePet { slot: 0, card_code: "601[0]".into(), card_id: "601".into(), name: "P1".into(), ap: 4, base_ap: 4, actions_left: 1, max_actions: 1, x: 0.0, y: 0.0 },
            LivePet { slot: 1, card_code: "601[0]".into(), card_id: "601".into(), name: "P2".into(), ap: 10, base_ap: 10, actions_left: 1, max_actions: 1, x: 0.0, y: 0.0 },
            LivePet { slot: 2, card_code: "601[0]".into(), card_id: "601".into(), name: "P3".into(), ap: 6, base_ap: 6, actions_left: 1, max_actions: 1, x: 0.0, y: 0.0 },
        ];
        st_q.enemies = vec![LiveEnemy {
            inst_id: 1,
            enemy_id: "queen_of_ages_weaver".into(),
            hp: 320,
            max_hp: 320,
            passive: "patience".into(),
            ability_queued: "snip_the_strings".into(),
            intent_type: "debuff".into(),
            ..Default::default()
        }];
        let mut sim_q = SimFight::from_live(&st_q, &db);
        sim_q.end_turn_and_advance(&db);
        assert_eq!(sim_q.pets.len(), 1, "Snip the Strings must unravel all but 1 Pet!");
        assert_eq!(sim_q.pets[0].ap, 10, "Highest-AP Pet must be the one that survives!");
    }

    #[test]
    fn on_player_death_instability_modifiers_card_add_void_stone_and_puppy_fetch_work() {
        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");

        // 1. `on_player_death` (Item 512: In Emergency, Break Glass -> heals 30% max HP & deletes 512!)
        let mut st = sample_battle_state(&db);
        st.spells.clear();
        st.potions.clear();
        st.hp = 10;
        st.max_hp = 50;
        st.threat = 25;
        st.artifacts = vec![LiveArtifact { id: "512".into(), ready: true, ..Default::default() }];
        st.enemies[0].intent_type = "buff".into();
        st.enemies[1].hp = 0;
        let mut sim = SimFight::from_live(&st, &db);
        sim.end_turn_and_advance(&db);
        assert_eq!(sim.hp, 15, "Item 512 must save player from fatal threat and heal 30% of 50 = 15 HP!");
        assert!(!sim.has_artifact("512"), "Item 512 must delete itself after saving once!");
        assert!(sim.death_save_used, "death_save_used flag must be set");

        // 2. Instability 011 (`One For All`), 012 (`Eroding Sanity`), 019 (`Adaption`), 022 (`What Comes Around`)!
        let mut st_in = sample_battle_state(&db);
        st_in.spells.clear();
        st_in.potions.clear();
        st_in.battle_round = 3; // Next turn becomes round 4 -> lvl 3 Eroding Sanity (starts 3 -> +2 threat) & lvl 3 Adaption (starts 4 -> -1 extra debuff!)
        st_in.threat = 0;
        st_in.instab_one_for_all = 1;
        st_in.instab_eroding_sanity = 3;
        st_in.instab_adaption = 3;
        st_in.instab_what_comes_around = 2;
        st_in.deck.clear();
        st_in.discard = vec!["001[0]".into(), "002[0]".into()];
        st_in.enemies[0].weak = 3;
        st_in.enemies[0].intent_type = "buff".into();
        st_in.enemies[1].hp = 0;
        let mut sim_in = SimFight::from_live(&st_in, &db);

        // 011 One For All: applying Vulnerable to enemy also gives player Vulnerable 1
        sim_in.apply_enemy_debuff(Some(0), false, None, "vulnerable", 2, 0, &db);
        assert_eq!(sim_in.vulnerable_player, 1, "Instability 011 must inflict Vulnerable 1 on player");

        // 022 What Comes Around: first reshuffle adds 2 Banes (951[0]), second reshuffle does NOT
        sim_in.reshuffle_discard(&db);
        assert_eq!(sim_in.deck.iter().filter(|c| *c == "951[0]").count(), 2, "Instability 022 lvl 2 must shuffle 2 Banes on first reshuffle");
        assert!(sim_in.what_comes_around_done);
        sim_in.discard.push("001[0]".into());
        sim_in.reshuffle_discard(&db);
        assert_eq!(sim_in.deck.iter().filter(|c| *c == "951[0]").count(), 2, "Instability 022 must NOT trigger a second time!");

        // 012 Eroding Sanity + 019 Adaption on round 3 -> round 4
        sim_in.end_turn_and_advance(&db);
        assert_eq!(sim_in.threat, 2, "Instability 012 lvl 3 at round 4 adds 4 - 3 + 1 = 2 extra threat!");
        // Weak started at 3: normal enemy-turn tick (-1) -> 2, Adaption extra tick (-1) -> 1!
        assert_eq!(sim_in.enemies[0].weak, 1, "Instability 019 lvl 3 at round 4 lowers enemy Weak by an extra 1!");

        // 3. `CardAddVoidStone` ("yellow" -> Stone 13, "red" -> Stone 10) + Puppy Stone (`35`, `fetch: true`) via `FetchCard`!
        let mut st_vs = sample_battle_state(&db);
        st_vs.hand = vec![mk_card(&db, "001[0]", 0)];
        st_vs.deck = vec!["002[0]".into()];
        st_vs.discard = vec!["002[1]35".into()]; // Smash+ with Puppy Stone (35) in discard!
        let mut sim_vs = SimFight::from_live(&st_vs, &db);
        let mut vctx = ExecCtx { card_code: Some("001[0]".into()), ..Default::default() };
        sim_vs.exec_op(&ScriptOp::CardAddVoidStone { stone: "yellow".into(), scope: "self".into() }, &mut vctx, &OwnerKind::None, &db);
        assert_eq!(sim_vs.hand[0].void_stone.as_deref(), Some("13"), "Yellow void stone must socket Stone 13!");
        assert_eq!(sim_vs.hand[0].code, "001[0]13");

        // FetchCard with Puppy Stone (`fetch: true`) pulls `002[1]35` from Discard to Hand!
        sim_vs.exec_op(&ScriptOp::FetchCard { card_code: "fetch".into(), to: "hand".into() }, &mut vctx, &OwnerKind::None, &db);
        assert!(sim_vs.hand.iter().any(|c| c.code == "002[1]35"), "Puppy Stone (35) Fetch must add card from Discard to Hand!");
    }
}
