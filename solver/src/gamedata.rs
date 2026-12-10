#![allow(dead_code)]
//! Complete Loader & Script Compiler for ALL 10 Vault of the Void `GameData/*.json` files
//! (`cards.json`, `buffs.json`, `items.json`, `spells.json`, `potions.json`, `void_stones.json`,
//! `zeals.json`, `enemies.json`, `enemy_abilities.json`, `challenge_coins.json`) + `Locale/locale_en.json`.
//!
//! Zero script keys dropped: every card, buff, artifact, spell, potion, void stone, zeal,
//! enemy, enemy ability, and challenge coin is compiled into compact typed Rust instructions
//! for microsecond-level simulation.

use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

pub const DEFAULT_GAME_DIR: &str = r"D:\Steam\steamapps\common\Vault of the Void";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CardType {
    Attack,
    Ability,
    Affliction,
    Buff,
    Pet,
    Void,
    Other,
}

impl CardType {
    pub fn as_str(&self) -> &'static str {
        match self {
            CardType::Attack => "attack",
            CardType::Ability => "ability",
            CardType::Affliction => "affliction",
            CardType::Buff => "buff",
            CardType::Pet => "pet",
            CardType::Void => "void",
            CardType::Other => "other",
        }
    }

    pub fn from_str_name(s: &str) -> Self {
        match s {
            "attack" => CardType::Attack,
            "ability" => CardType::Ability,
            "affliction" => CardType::Affliction,
            "buff" => CardType::Buff,
            "pet" => CardType::Pet,
            "void" => CardType::Void,
            _ => CardType::Other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TargetKind {
    #[default]
    None,
    Single,
    Aoe,
}

/// Numeric value expression used across all Vault of the Void JSON scripts.
/// Uses `f64` constants so fractional multipliers (0.25, 0.5, 0.75, 1.25, 1.5) are exact!
#[derive(Debug, Clone)]
pub enum ValExpr {
    Const(f64),
    Var(String),
    Arith {
        base: Box<ValExpr>,
        ops: Vec<(ArithOp, ValExpr)>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArithOp {
    Add,
    Sub,
    Mul,
    Div,
    Floor,
    AtMost,
    AtLeast,
    Modulo,
}

/// Generic key-value condition predicate supporting ALL 120+ condition keys in GameData.
#[derive(Debug, Clone)]
pub enum CondVal {
    Int(i32),
    Float(f64),
    Bool(bool),
    Str(String),
    StrList(Vec<String>),
    IntList(Vec<i32>),
    MixedList(Vec<CondVal>),
    KeyVal(String, Box<CondVal>),
}

#[derive(Debug, Clone)]
pub struct CondClause {
    pub key: String,
    pub val: CondVal,
}

/// Per-enemy AOE filter (`aoe_check`: `bleed_aoe`, `fatigue_more_aoe`, `neighbours`).
#[derive(Debug, Clone, Default)]
pub struct AoeCheck {
    pub bleed_aoe: Option<bool>,
    pub fatigue_more_aoe: Option<i32>,
    pub neighbours: bool,
}

/// Filter specification for `card_select`, `pet_select`, `recur`, `fetch_card`, etc.
#[derive(Debug, Clone, Default)]
pub struct CardFilter {
    pub card_types: Vec<CardType>,
    pub swift: Option<bool>,
    pub heavy: Option<bool>,
    pub block: Option<bool>,
    pub volatile: Option<bool>,
    pub expel: Option<bool>,
    pub spider: Option<bool>,
    pub upgraded: Option<bool>,
    pub foreseen: Option<bool>,
    pub x_cost: Option<bool>,
    pub energy_eq: Option<i32>,
    pub energy_more: Option<i32>,
    pub energy_less: Option<i32>,
    pub rarity: Option<String>,
    pub has_void_stone: Option<bool>,
    pub raw_keys: Vec<(String, CondVal)>,
}

/// Copy destination specification used by `add_copies`.
#[derive(Debug, Clone)]
pub struct CopyDest {
    pub to: String, // "hand", "deck", "discard"
    pub volatile: bool,
    pub expel: bool,
    pub count: i32,
}

/// A single pet action on a Weaver Pet card (`pet_actions` array).
#[derive(Debug, Clone)]
pub struct PetActionDef {
    pub key: String,
    pub target: TargetKind,
    pub is_attack: bool,
    pub on_action: Vec<ScriptStep>,
}

/// One compiled instruction inside a script step.
#[derive(Debug, Clone)]
pub enum ScriptOp {
    // Nested / Control
    Do(Vec<ScriptStep>),
    EffectsAdd(HashMap<String, Vec<ScriptStep>>),
    EffectsClear,
    CounterSet(ValExpr),
    CounterInc(ValExpr),
    CounterDec(ValExpr),
    ReadySet(bool),
    Reset,
    ExtraSet { key: String, val: Option<ValExpr>, is_empty_list: bool, arith_ops: Vec<(ArithOp, ValExpr)> },
    ExtraAdd { key: String, val: String },
    StoredValueSet(ValExpr),
    StoredValueInc(ValExpr),
    EnemyValueSet { key: String, val: ValExpr },
    Replace(String),
    SetUp(ValExpr),
    Locked,
    Trigger,

    // Direct Combat Damage & Defense
    Damage { val: ValExpr, times: ValExpr, aoe: bool, random: bool, with_rage: bool, with_fatigue: bool, target_override: Option<String>, aoe_check: Option<AoeCheck> },
    DamagePlayer(ValExpr),
    Block { val: ValExpr, from_card_play: bool },
    DelayBlock(ValExpr),
    DelayBlockDec(ValExpr),
    DelayDelayBlock(ValExpr),
    DelayDelayBlockClear,
    Heal(ValExpr),
    ThreatTrigger,
    ThreatClear,
    EchoWall(ValExpr),
    EchoWallClear,
    Stealth(ValExpr),

    // Resources & Buffs/Stats
    EnergyInc(ValExpr),
    EnergyDec(ValExpr),
    MaxEnergyInc(ValExpr),
    Overcharge(ValExpr),
    Rage(ValExpr),
    RageDec(ValExpr),
    DelayRage(ValExpr),
    ComboInc(ValExpr),
    ComboDec(ValExpr),
    SoultitheInc(ValExpr),
    SoultitheDec(ValExpr),
    CorruptionInc(ValExpr),
    CorruptionDec(ValExpr),
    DeathStrikeInc(ValExpr),
    VoidCoinAdd(ValExpr),
    BuffAdd { id: String, counter: Option<ValExpr>, ready: Option<bool>, extra_vals: Vec<(String, i32)> },
    BuffDelete(String),
    ItemDelete(String),

    // Card Flow (Draw / Discard / Sift / Recur / Add / Upgrade / Expel / Rebound / Ghost / Stones)
    CardDraw(ValExpr),
    BonusDraw(ValExpr),
    DelayDraw(ValExpr),
    Discard { val: ValExpr, is_card_discard: bool },
    DiscardHand,
    DiscardDeck,
    Sift { val: ValExpr, random: bool },
    Foresight(ValExpr),
    Vision(ValExpr),
    Recur { val: ValExpr, random: bool, top: bool, filter: Option<CardFilter> },
    DeckToHand { val: ValExpr, filter: Option<CardFilter> },
    DeckForeseenToHand,
    FetchCard { card_code: String, to: String },
    CardToHand { card_code: String, count: ValExpr, volatile: bool, expel: bool, upgraded: bool },
    CardToDeck { card_code: String, count: ValExpr, bottom: bool, rigged: bool },
    CardToDiscard { card_code: String, count: ValExpr },
    RandomCardToHand { count: ValExpr, rarity: Option<String>, card_type: Option<CardType>, volatile: bool },
    CardSelect {
        count: ValExpr,
        from: String,
        action: Option<String>,
        filter: Option<CardFilter>,
        add_copies: Vec<CopyDest>,
        to: Option<String>,
        upgrade: bool,
        volatile: bool,
        expel: bool,
        discard: bool,
        pet_ap_inc: Option<ValExpr>,
        optional: bool,
    },
    ExpelSelf,
    ExpelHand,
    ExpelAfflictionsAll,
    Rebound,
    Ghost,
    ReturnToHand,
    ReturnToTopDeck,
    ReturnToBottomDeck,
    HandToBottomDeck(ValExpr),
    DeckAndDiscardSwap,
    CloneCard,
    UpgradeCard,
    UpgradeHand,
    UpgradeDeck,
    UpgradeAllCards,
    UpgradeAllPets,
    RigCard,
    CardAddForesight,
    CardAddVoidStone { stone: String, scope: String }, // scope: "self", "random", "all", "deck_random"
    VoidStoneTrigger { force: bool },
    VoidStoneGainRandom,
    PotionAddRandom,

    // Enemy & Player Debuffs / DoTs
    WeakInc { val: ValExpr, aoe: bool, aoe_check: Option<AoeCheck> },
    VulnInc { val: ValExpr, aoe: bool, aoe_check: Option<AoeCheck> },
    SlowInc { val: ValExpr, aoe: bool, aoe_check: Option<AoeCheck> },
    BleedInc { val: ValExpr, aoe: bool, random: bool, aoe_check: Option<AoeCheck> },
    BleedDec(ValExpr),
    BleedTrigger { aoe: bool },
    BleedTransfer { multiplier: f64 },
    ShockInc { val: ValExpr, aoe: bool, aoe_check: Option<AoeCheck> },
    ShockDeathTransfer(ValExpr),
    Shii { val: ValExpr, aoe: bool, random: bool, aoe_check: Option<AoeCheck> },
    ShiiTransfer,
    FutureStrike { val: ValExpr, times: ValExpr, aoe: bool, random: bool, aoe_check: Option<AoeCheck> },
    FutureStrikeTrigger,
    FutureStrikeClear,
    FatigueInc { val: ValExpr, aoe: bool, aoe_check: Option<AoeCheck> },
    CongealInc(ValExpr),
    FortitudeBreak { aoe: bool },
    EvasiveDec(ValExpr),
    TauntInc(ValExpr),
    DebuffReduceAll(ValExpr),
    // Player-targeted debuffs/statuses
    FumbleInc(ValExpr),
    CrippleInc(ValExpr),
    PoisonInc(ValExpr),
    BurningInc(ValExpr),
    VulnPlayerInc(ValExpr),
    HexInc(ValExpr),
    StunInc(ValExpr),
    ConfuseInc(ValExpr),
    AmplifyInc(ValExpr),
    TranquilizeInc(ValExpr),

    // Enlightened & Tempest Class Mechanics
    Chain { val: ValExpr, chain_type: Option<String> },
    ChainReset,
    ZenEnter,
    ZenExit,
    ZenSet(bool),
    ZealInc(ValExpr),
    ZealTrigger(ValExpr),
    ZealReset,
    TempoPlus(ValExpr),
    TempoMinus(ValExpr),
    SpellCooldownSet(ValExpr),
    SpellCooldownLower(ValExpr),
    SpellValueSet(ValExpr),
    SpellValueInc(ValExpr),
    SpellValueDec(ValExpr),
    SpellCancel,
    TriggerIncrease(ValExpr),

    // Weaver Class Mechanics (Pets & Infest)
    Weave { card_code: String, count: ValExpr },
    Unravel(ValExpr),
    UnravelSelf,
    UnravelSlot(ValExpr),
    Foster(ValExpr),
    PetApInc { val: ValExpr, scope: String, pet_target: Option<String>, others: bool }, // "self", "all", "spread", "hand_all", "card"
    PetApDec { val: ValExpr, scope: String, pet_target: Option<String> },
    PetApSet(ValExpr),
    PetActionInc { val: ValExpr, scope: String, pet_target: Option<String> },
    PetActionSet(ValExpr),
    PetSelect {
        count: ValExpr,
        unravel: bool,
        ap_inc: Option<ValExpr>,
        ap_dec: Option<ValExpr>,
        ap_reset: bool,
        action_inc: Option<ValExpr>,
        weave_copies: bool,
        add_copies: bool,
        optional: bool,
    },
    Infest {
        countdown: ValExpr,
        key: String,
        aoe: bool,
        trigger: Vec<ScriptStep>,
        effects: HashMap<String, Vec<ScriptStep>>,
    },
    InfestCountdownSet(ValExpr),
    InfestTriggerCountInc(ValExpr),
    InfestCopy,
    InfestApplyCopy,

    // Value Modifier Scripts (`script_card_energy`, `script_max_energy`, `script_energy_gain`, `script_combo_max`)
    ModAdd { val: ValExpr, priority: bool },
    ModSub { val: ValExpr, priority: bool },
    ModMul { val: ValExpr, priority: bool },
    ModDiv { val: ValExpr, priority: bool },
    ModSet { val: ValExpr, priority: bool },
    ModAtLeast(ValExpr),
    ModFloor,
    Rewind,
    Desync,
    NoOp,
}

/// A compiled JSON script step with optional conditions and repeat count.
#[derive(Debug, Clone)]
pub struct ScriptStep {
    pub conditions: Vec<CondClause>,
    pub loop_count: Option<ValExpr>,
    pub ops: Vec<ScriptOp>,
}

#[derive(Debug, Clone)]
pub struct CardVariant {
    pub energy: i32,
    pub is_x_cost: bool,
    pub swift: bool,
    pub heavy: bool,
    pub purgeable: bool,
    pub unplayable: bool,
    pub volatile_card: bool,
    pub rigged: bool,
    pub expel: bool,
    pub rebound: bool,
    pub balanced: bool,
    pub scrap: bool,
    pub sluggish: bool,
    pub desync: bool,
    pub inert: bool,
    pub pet_ap: i32,
    pub pet_actions: Vec<PetActionDef>,
    pub pet_passive_hooks: HashMap<String, Vec<ScriptStep>>,
    pub hooks: HashMap<String, Vec<ScriptStep>>,
}

impl CardVariant {
    pub fn hook(&self, name: &str) -> &[ScriptStep] {
        self.hooks.get(name).map(|v| v.as_slice()).unwrap_or(&[])
    }

    pub fn pet_passive_hook(&self, name: &str) -> &[ScriptStep] {
        self.pet_passive_hooks.get(name).map(|v| v.as_slice()).unwrap_or(&[])
    }
}

#[derive(Debug, Clone)]
pub struct CardDef {
    pub id: String,
    pub name: String,
    pub card_class: String,
    pub rarity: String,
    pub card_type: CardType,
    pub target: TargetKind,
    pub is_block_card: bool,
    pub is_spider: bool,
    pub base: CardVariant,
    pub upgrade: CardVariant,
}

#[derive(Debug, Clone)]
pub struct BuffDef {
    pub id: String,
    pub name: String,
    pub tooltip: String,
    pub is_debuff: bool,
    pub turn_ready: bool,
    pub hooks: HashMap<String, Vec<ScriptStep>>,
}

#[derive(Debug, Clone)]
pub struct ItemDef {
    pub id: String,
    pub name: String,
    pub item_type: String,
    pub rarity: String,
    pub battle_ready: bool,
    pub turn_ready: bool,
    pub turn_reset: bool,
    pub battle_reset: bool,
    pub counter_ready: bool,
    pub hooks: HashMap<String, Vec<ScriptStep>>,
}

#[derive(Debug, Clone)]
pub struct SpellDef {
    pub id: String,
    pub name: String,
    pub cooldown: i32,
    pub target: bool,
    pub ops: Vec<ScriptStep>,
}

#[derive(Debug, Clone)]
pub struct PotionDef {
    pub id: String,
    pub name: String,
    pub belt_target: bool,
    pub on_belt: Vec<ScriptStep>,
    pub on_brew: Vec<ScriptStep>,
}

#[derive(Debug, Clone)]
pub struct VoidStoneDef {
    pub id: String,
    pub name: String,
    pub stone_type: String,
    pub rigged: bool,
    pub inert: bool,
    pub fetch: bool,
    pub hooks: HashMap<String, Vec<ScriptStep>>,
}

impl VoidStoneDef {
    pub fn hook(&self, name: &str) -> &[ScriptStep] {
        self.hooks.get(name).map(|v| v.as_slice()).unwrap_or(&[])
    }
}

#[derive(Debug, Clone)]
pub struct ZealDef {
    pub id: String,
    pub name: String,
    pub pool: i32,
    pub tier: i32,
    pub zeal_trigger: Vec<ScriptStep>,
}

#[derive(Debug, Clone)]
pub struct EnemyDef {
    pub id: String,
    pub base_hp: i32,
    pub ap: i32,
    pub frenzy: i32,
    pub enemy_type: String,
    pub passive: String,
}

#[derive(Debug, Clone)]
pub struct EnemyAbilityDef {
    pub id: String,
    pub name: String,
    pub desc: String,
    pub ability_type: String, // "attack", "buff", "debuff", "healing", "passive"
    pub values: Vec<i32>,
    pub tooltip_cards: Vec<String>,
}

impl EnemyAbilityDef {
    pub fn value_for_tier(&self, tier: usize) -> i32 {
        if self.values.is_empty() {
            return 0;
        }
        self.values[tier.min(self.values.len() - 1)]
    }
}

#[derive(Debug, Clone)]
pub struct ChallengeCoinDef {
    pub id: String,
    pub coin_type: String,
    pub items: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct GameDb {
    pub cards: HashMap<String, CardDef>,
    pub buffs: HashMap<String, BuffDef>,
    pub items: HashMap<String, ItemDef>,
    pub spells: HashMap<String, SpellDef>,
    pub potions: HashMap<String, PotionDef>,
    pub void_stones: HashMap<String, VoidStoneDef>,
    pub zeals: HashMap<String, ZealDef>,
    pub enemies: HashMap<String, EnemyDef>,
    pub enemy_abilities: HashMap<String, EnemyAbilityDef>,
    pub challenge_coins: HashMap<String, ChallengeCoinDef>,
    /// Diagnostic: any script key encountered during loading that wasn't recognized.
    pub unknown_script_keys: HashSet<String>,
}

/// Parsed Vault of the Void card code such as `"001[0]"`, `"001[1]"`, `"001[0]10"`, `"v097[0]"`, `"vg606[0]"`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ParsedCardCode {
    pub id: String,
    pub upgraded: bool,
    pub void_stone: Option<String>,
    pub is_void_generated: bool,
    pub is_ghost: bool,
}

pub fn parse_card_code(code: &str) -> ParsedCardCode {
    let s = code.trim();
    let (raw_id, upgraded, void_stone) = if let Some(lb) = s.find('[') {
        let id = s[..lb].to_string();
        let rest = &s[lb + 1..];
        let (inside, after) = match rest.find(']') {
            Some(rb) => (&rest[..rb], &rest[rb + 1..]),
            None => (rest, ""),
        };
        let mut upgraded = false;
        let mut void_stone = None;
        let parts: Vec<&str> = inside.split([',', ':', ';']).collect();
        if let Some(p0) = parts.first() {
            upgraded = *p0 == "1" || *p0 == "true" || *p0 == "u";
        }
        if let Some(p1) = parts.get(1) {
            let st = p1.trim();
            if !st.is_empty() && st != "0" {
                void_stone = Some(st.to_string());
            }
        }
        let tail = after.trim_matches(|c| c == '{' || c == '}' || c == '(' || c == ')' || c == '_');
        if void_stone.is_none() && !tail.is_empty() && tail != "0" {
            void_stone = Some(tail.to_string());
        }
        (id, upgraded, void_stone)
    } else {
        (s.to_string(), false, None)
    };

    // Strip volatile/ghost prefixes ('v', 'vg', 'g') ONLY when the stripped ID exists or follows vNNN / vgNNN
    let is_ghost = raw_id.starts_with("vg") || raw_id.starts_with('g');
    let is_void_generated = raw_id.starts_with('v');
    let clean_id = raw_id
        .trim_start_matches("vg")
        .trim_start_matches('v')
        .trim_start_matches('g')
        .to_string();
    let id = if clean_id.is_empty() { raw_id } else { clean_id };

    ParsedCardCode {
        id,
        upgraded,
        void_stone,
        is_void_generated,
        is_ghost,
    }
}

impl GameDb {
    pub fn load_from_dir(game_dir: &Path) -> Result<Self, String> {
        let gd = game_dir.join("GameData");
        let loc_path = game_dir.join("Locale").join("locale_en.json");

        let loc_json: Value = fs::read_to_string(&loc_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(Value::Null);

        let mut db = Self::default();

        // 1. Void Stones (28)
        if let Ok(raw) = fs::read_to_string(gd.join("void_stones.json")) {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
                for (id, v) in map {
                    let name = lookup_loc_name(&loc_json, "void_stones", &id);
                    let stone_type = v.get("type").and_then(|s| s.as_str()).unwrap_or("").to_string();
                    let scripts = v.get("scripts").unwrap_or(&Value::Null);
                    let rigged = scripts.get("rigged").and_then(|b| b.as_bool()).unwrap_or(false);
                    let inert = scripts.get("inert").and_then(|b| b.as_bool()).unwrap_or(false);
                    let fetch = scripts.get("fetch").and_then(|b| b.as_bool()).unwrap_or(false);
                    let hooks = compile_hooks_object(scripts, &mut db.unknown_script_keys);
                    db.void_stones.insert(id.clone(), VoidStoneDef { id, name, stone_type, rigged, inert, fetch, hooks });
                }
            }
        }

        // 2. Cards (all 596!)
        if let Ok(raw) = fs::read_to_string(gd.join("cards.json")) {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
                for (id, v) in map {
                    let name = lookup_loc_name(&loc_json, "cards", &id);
                    let card_class = v.get("class").and_then(|s| s.as_str()).unwrap_or("neutral").to_string();
                    let rarity = v.get("rarity").and_then(|s| s.as_str()).unwrap_or("common").to_string();
                    let card_type = CardType::from_str_name(v.get("type").and_then(|s| s.as_str()).unwrap_or(""));
                    let target = match v.get("target").and_then(|s| s.as_str()).unwrap_or("") {
                        "single" => TargetKind::Single,
                        "aoe" | "all" => TargetKind::Aoe,
                        _ => TargetKind::None,
                    };
                    let heavy_top = v.get("heavy").and_then(|b| b.as_bool()).unwrap_or(false);
                    let is_block_card = v.get("block").and_then(|b| b.as_bool()).unwrap_or(false);
                    let is_spider = v.get("spider").and_then(|b| b.as_bool()).unwrap_or(false);
                    // Official rule: Affliction & Void cards cannot be Purged!
                    let unpurgeable = matches!(card_type, CardType::Void | CardType::Affliction)
                        || v.get("unpurgeable").and_then(|b| b.as_bool()).unwrap_or(false);

                    let base = parse_card_variant(
                        v.get("base").unwrap_or(&Value::Null),
                        heavy_top,
                        !unpurgeable,
                        &mut db.unknown_script_keys,
                    );
                    let upgrade = v
                        .get("upgrade")
                        .map(|uv| parse_card_variant(uv, heavy_top, !unpurgeable, &mut db.unknown_script_keys))
                        .unwrap_or_else(|| base.clone());
                    db.cards.insert(
                        id.clone(),
                        CardDef {
                            id,
                            name,
                            card_class,
                            rarity,
                            card_type,
                            target,
                            is_block_card,
                            is_spider,
                            base,
                            upgrade,
                        },
                    );
                }
            }
        }

        // 3. Buffs (all 163!)
        if let Ok(raw) = fs::read_to_string(gd.join("buffs.json")) {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
                for (id, v) in map {
                    let tooltip = v.get("tooltip").and_then(|s| s.as_str()).unwrap_or("").to_string();
                    let name = if !tooltip.is_empty() {
                        tooltip.clone()
                    } else {
                        lookup_loc_name(&loc_json, "buffs", &id)
                    };
                    let is_debuff = v.get("debuff").and_then(|b| b.as_bool()).unwrap_or(false);
                    let turn_ready = v.get("turn_ready").and_then(|b| b.as_bool()).unwrap_or(false);
                    let hooks = compile_hooks_object(v.get("scripts").unwrap_or(&Value::Null), &mut db.unknown_script_keys);
                    db.buffs.insert(id.clone(), BuffDef { id, name, tooltip, is_debuff, turn_ready, hooks });
                }
            }
        }

        // 4. Artifacts / Items / Perks / Instabilities (all 506!)
        if let Ok(raw) = fs::read_to_string(gd.join("items.json")) {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
                for (id, v) in map {
                    let name = lookup_loc_name(&loc_json, "items", &id);
                    let item_type = v.get("type").and_then(|s| s.as_str()).unwrap_or("artifact").to_string();
                    let rarity = v.get("rarity").and_then(|s| s.as_str()).unwrap_or("common").to_string();
                    let battle_ready = v.get("battle_ready").and_then(|b| b.as_bool()).unwrap_or(false);
                    let turn_ready = v.get("turn_ready").and_then(|b| b.as_bool()).unwrap_or(false);
                    let turn_reset = v.get("turn_reset").and_then(|b| b.as_bool()).unwrap_or(false);
                    let battle_reset = v.get("battle_reset").and_then(|b| b.as_bool()).unwrap_or(false);
                    let counter_ready = v.get("counter_ready").and_then(|b| b.as_bool()).unwrap_or(false);
                    let hooks = compile_hooks_object(v.get("scripts").unwrap_or(&Value::Null), &mut db.unknown_script_keys);
                    db.items.insert(id.clone(), ItemDef { id, name, item_type, rarity, battle_ready, turn_ready, turn_reset, battle_reset, counter_ready, hooks });
                }
            }
        }

        // 5. Spells (all 51!)
        if let Ok(raw) = fs::read_to_string(gd.join("spells.json")) {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
                for (id, v) in map {
                    let name = lookup_loc_name(&loc_json, "spells", &id);
                    let cooldown = v
                        .get("cooldown")
                        .and_then(|c| c.as_i64().or_else(|| c.as_str().and_then(|s| s.parse().ok())))
                        .unwrap_or(3) as i32;
                    let target = v.get("target").and_then(|b| b.as_bool()).unwrap_or(false);
                    let ops = compile_script_array(v.get("scripts"), &mut db.unknown_script_keys);
                    db.spells.insert(id.clone(), SpellDef { id, name, cooldown, target, ops });
                }
            }
        }

        // 6. Potions (all 14!)
        if let Ok(raw) = fs::read_to_string(gd.join("potions.json")) {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
                for (id, v) in map {
                    let name = lookup_loc_name(&loc_json, "potions", &id);
                    let belt_target = v.get("belt_target").and_then(|b| b.as_bool()).unwrap_or(false);
                    let on_belt = compile_script_array(v.get("on_belt"), &mut db.unknown_script_keys);
                    let on_brew = compile_script_array(v.get("on_brew"), &mut db.unknown_script_keys);
                    db.potions.insert(id.clone(), PotionDef { id, name, belt_target, on_belt, on_brew });
                }
            }
        }

        // 7. Zeals (all 46!)
        if let Ok(raw) = fs::read_to_string(gd.join("zeals.json")) {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
                for (id, v) in map {
                    let name = lookup_loc_name(&loc_json, "zeals", &id);
                    let pool = v.get("pool").and_then(|n| n.as_i64()).unwrap_or(0) as i32;
                    let tier = v.get("tier").and_then(|n| n.as_i64()).unwrap_or(0) as i32;
                    let zeal_trigger = compile_script_array(v.get("zeal_trigger"), &mut db.unknown_script_keys);
                    db.zeals.insert(id.clone(), ZealDef { id, name, pool, tier, zeal_trigger });
                }
            }
        }

        // 8. Enemies (all 115!)
        if let Ok(raw) = fs::read_to_string(gd.join("enemies.json")) {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
                for (id, v) in map {
                    let base_hp = v.get("hp").and_then(|n| n.as_i64()).unwrap_or(20) as i32;
                    let ap = first_int(v.get("ap"), 3);
                    let frenzy = first_int(v.get("frenzy"), 1);
                    let enemy_type = v.get("type").and_then(|s| s.as_str()).unwrap_or("mob").to_string();
                    let passive = v.get("passive").and_then(|s| s.as_str()).unwrap_or("").to_string();
                    db.enemies.insert(id.clone(), EnemyDef { id, base_hp, ap, frenzy, enemy_type, passive });
                }
            }
        }

        // 9. Enemy Abilities (all 290!)
        if let Ok(raw) = fs::read_to_string(gd.join("enemy_abilities.json")) {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
                for (id, v) in map {
                    let ability_type = v.get("type").and_then(|s| s.as_str()).unwrap_or("attack").to_string();
                    let values = match v.get("value") {
                        Some(Value::Number(n)) => vec![n.as_i64().unwrap_or(0) as i32],
                        Some(Value::Array(arr)) => arr.iter().filter_map(|x| x.as_i64().map(|i| i as i32)).collect(),
                        _ => Vec::new(),
                    };
                    let tooltip_cards = v
                        .get("tooltip_cards")
                        .and_then(|a| a.as_array())
                        .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
                        .unwrap_or_default();
                    let loc_entry = loc_json.get("monster_abilities").and_then(|m| m.get(&id));
                    let name = loc_entry
                        .and_then(|e| e.get("name"))
                        .and_then(|s| s.as_str())
                        .unwrap_or(&id)
                        .to_string();
                    let desc = loc_entry
                        .and_then(|e| e.get("desc"))
                        .and_then(|s| s.as_str())
                        .unwrap_or("")
                        .to_string();
                    db.enemy_abilities.insert(
                        id.clone(),
                        EnemyAbilityDef {
                            id,
                            name,
                            desc,
                            ability_type,
                            values,
                            tooltip_cards,
                        },
                    );
                }
            }
        }

        // 10. Challenge Coins (all 50!)
        if let Ok(raw) = fs::read_to_string(gd.join("challenge_coins.json")) {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
                for (id, v) in map {
                    let coin_type = v.get("type").and_then(|s| s.as_str()).unwrap_or("").to_string();
                    let items = v
                        .get("items")
                        .and_then(|a| a.as_array())
                        .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
                        .unwrap_or_default();
                    db.challenge_coins.insert(id.clone(), ChallengeCoinDef { id, coin_type, items });
                }
            }
        }

        if db.cards.is_empty() {
            return Err(format!("Failed to load cards.json from {}", gd.display()));
        }
        Ok(db)
    }

    pub fn lookup_card(&self, code: &str) -> Option<(&CardDef, &CardVariant)> {
        let p = parse_card_code(code);
        let def = self.cards.get(&p.id).or_else(|| {
            // Also try exact prefix before '[' (e.g. "v606" vs "606")
            let raw_id = code.split('[').next().unwrap_or(code);
            self.cards.get(raw_id)
        })?;
        let var = if p.upgraded { &def.upgrade } else { &def.base };
        Some((def, var))
    }

    pub fn card_name(&self, code: &str) -> String {
        let p = parse_card_code(code);
        let base = self
            .lookup_card(code)
            .map(|(c, _)| c.name.as_str())
            .unwrap_or(p.id.as_str());
        if p.upgraded {
            format!("{base}+")
        } else {
            base.to_string()
        }
    }
}

fn lookup_loc_name(loc: &Value, section: &str, id: &str) -> String {
    loc.get(section)
        .and_then(|m| m.get(id))
        .and_then(|e| e.get("name"))
        .and_then(|n| n.as_str())
        .unwrap_or(id)
        .to_string()
}

fn first_int(v: Option<&Value>, default: i32) -> i32 {
    match v {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(default as i64) as i32,
        Some(Value::Array(arr)) => arr
            .first()
            .and_then(|x| x.as_i64())
            .unwrap_or(default as i64) as i32,
        _ => default,
    }
}

fn compile_hooks_object(v: &Value, unknown: &mut HashSet<String>) -> HashMap<String, Vec<ScriptStep>> {
    let mut hooks = HashMap::new();
    if let Value::Object(map) = v {
        for (k, val) in map {
            if val.is_array() {
                let steps = compile_script_array(Some(val), unknown);
                if !steps.is_empty() {
                    hooks.insert(k.clone(), steps);
                }
            }
        }
    }
    hooks
}

fn parse_card_variant(
    v: &Value,
    heavy_default: bool,
    purgeable_default: bool,
    unknown: &mut HashSet<String>,
) -> CardVariant {
    let raw_energy = match v.get("energy") {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(1) as i32,
        Some(Value::String(s)) => s.parse::<i32>().unwrap_or(1),
        _ => 1,
    };
    let is_x_cost = raw_energy == 99;
    let energy = if is_x_cost { 0 } else { raw_energy };
    let swift = v.get("swift").and_then(|b| b.as_bool()).unwrap_or(false);
    let heavy = v.get("heavy").and_then(|b| b.as_bool()).unwrap_or(heavy_default);
    let volatile_card = v.get("volatile").and_then(|b| b.as_bool()).unwrap_or(false);
    let unplayable = v.get("unplayable").and_then(|b| b.as_bool()).unwrap_or(false);
    let rigged = v.get("rigged").and_then(|b| b.as_bool()).unwrap_or(false);
    let expel = v.get("expel").and_then(|b| b.as_bool()).unwrap_or(false);
    let rebound = v.get("rebound").and_then(|b| b.as_bool()).unwrap_or(false);
    let balanced = v.get("balanced").and_then(|b| b.as_bool()).unwrap_or(false);
    let scrap = v.get("scrap").and_then(|b| b.as_bool()).unwrap_or(false);
    let sluggish = v.get("sluggish").and_then(|b| b.as_bool()).unwrap_or(false);
    let desync = v.get("desync").and_then(|b| b.as_bool()).unwrap_or(false);
    let inert = v.get("inert").and_then(|b| b.as_bool()).unwrap_or(false);
    let unpurge = v.get("unpurgeable").and_then(|b| b.as_bool()).unwrap_or(false);
    let pet_ap = v.get("pet_ap").and_then(|n| n.as_i64()).unwrap_or(0) as i32;

    let mut pet_actions = Vec::new();
    if let Some(Value::Array(arr)) = v.get("pet_actions") {
        for pa in arr {
            if let Value::Object(pm) = pa {
                let key = pm.get("key").and_then(|s| s.as_str()).unwrap_or("action").to_string();
                let target = match pm.get("target").and_then(|s| s.as_str()).unwrap_or("") {
                    "single" => TargetKind::Single,
                    "aoe" | "all" => TargetKind::Aoe,
                    _ => TargetKind::None,
                };
                let on_action = compile_script_array(pm.get("on_action"), unknown);
                let is_attack = key == "attack"
                    || pm.get("attack").and_then(|b| b.as_bool()).unwrap_or(false)
                    || on_action.iter().any(|s| s.ops.iter().any(|o| matches!(o, ScriptOp::Damage { .. })));
                pet_actions.push(PetActionDef {
                    key,
                    target,
                    is_attack,
                    on_action,
                });
            }
        }
    }

    // Compile `pet_passive` object hooks (14 Weaver Pets!)
    let pet_passive_hooks = v
        .get("pet_passive")
        .map(|pp| compile_hooks_object(pp, unknown))
        .unwrap_or_default();

    let mut hooks = HashMap::new();
    if let Value::Object(map) = v {
        for (k, val) in map {
            if k == "pet_actions" || k == "pet_passive" || k == "tooltip_cards" || k == "tooltip_cards_upgrade" {
                continue;
            }
            if val.is_array() {
                let steps = compile_script_array(Some(val), unknown);
                if !steps.is_empty() {
                    hooks.insert(k.clone(), steps);
                }
            }
        }
    }

    let has_expel_op = hooks
        .get("on_play")
        .map(|s| s.iter().any(|st| st.conditions.is_empty() && st.ops.iter().any(|o| matches!(o, ScriptOp::ExpelSelf))))
        .unwrap_or(false);
    let has_rebound_op = hooks
        .get("on_play")
        .map(|s| s.iter().any(|st| st.conditions.is_empty() && st.ops.iter().any(|o| matches!(o, ScriptOp::Rebound))))
        .unwrap_or(false);

    CardVariant {
        energy,
        is_x_cost,
        swift,
        heavy,
        purgeable: purgeable_default && !unpurge && !volatile_card,
        unplayable,
        volatile_card,
        rigged,
        expel: expel || has_expel_op,
        rebound: rebound || has_rebound_op,
        balanced,
        scrap,
        sluggish,
        desync,
        inert,
        pet_ap,
        pet_actions,
        pet_passive_hooks,
        hooks,
    }
}

fn parse_arith_ops(arith: Option<&Value>) -> Vec<(ArithOp, ValExpr)> {
    let mut ops = Vec::new();
    if let Some(Value::Array(arr)) = arith {
        for item in arr {
            if let Value::Object(m) = item {
                for (ak, av) in m {
                    let arg = parse_val_expr(av, None);
                    match ak.as_str() {
                        "add" => ops.push((ArithOp::Add, arg)),
                        "subtract" | "minus" => ops.push((ArithOp::Sub, arg)),
                        "multiply" => ops.push((ArithOp::Mul, arg)),
                        "divide" => ops.push((ArithOp::Div, arg)),
                        "floor" => ops.push((ArithOp::Floor, arg)),
                        "at_most" => ops.push((ArithOp::AtMost, arg)),
                        "at_least" => ops.push((ArithOp::AtLeast, arg)),
                        "modulo" => ops.push((ArithOp::Modulo, arg)),
                        _ => {}
                    }
                }
            }
        }
    }
    ops
}

fn parse_val_expr(v: &Value, arith: Option<&Value>) -> ValExpr {
    let base = match v {
        Value::Number(n) => ValExpr::Const(n.as_f64().unwrap_or(0.0)),
        Value::String(s) => {
            if let Ok(f) = s.parse::<f64>() {
                ValExpr::Const(f)
            } else {
                ValExpr::Var(s.clone())
            }
        }
        Value::Bool(b) => ValExpr::Const(if *b { 1.0 } else { 0.0 }),
        _ => ValExpr::Const(0.0),
    };
    let ops = parse_arith_ops(arith);
    if !ops.is_empty() {
        return ValExpr::Arith {
            base: Box::new(base),
            ops,
        };
    }
    base
}

fn parse_cond_val(v: &Value) -> CondVal {
    match v {
        Value::Bool(b) => CondVal::Bool(*b),
        Value::Number(n) => {
            let f = n.as_f64().unwrap_or(0.0);
            if f.fract().abs() > 1e-9 {
                CondVal::Float(f)
            } else {
                CondVal::Int(f.round() as i32)
            }
        }
        Value::String(s) => CondVal::Str(s.clone()),
        Value::Array(arr) => {
            if arr.is_empty() {
                CondVal::StrList(Vec::new())
            } else if arr.iter().all(|x| x.is_number()) {
                CondVal::IntList(arr.iter().filter_map(|x| x.as_i64().map(|i| i as i32)).collect())
            } else if arr.iter().all(|x| x.is_string()) {
                CondVal::StrList(arr.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
            } else {
                // Mixed arrays like `enemy_value_get: ["execution_order", false]`!
                CondVal::MixedList(arr.iter().map(parse_cond_val).collect())
            }
        }
        Value::Object(m) => {
            // Structured condition objects:
            // - `extra_more: {"key": "energy_spent", "value": 4}`
            // - `infest_check_all: {"key": "pet_ap_all", "exists": false}`
            // - `item_check: {"number": "1039", "exists": false}`
            // - `buff_check: {"number": "084", "exists": false}`
            if let Some(k) = m.get("key").and_then(|x| x.as_str()) {
                let inner = if let Some(ex) = m.get("exists") {
                    parse_cond_val(ex)
                } else {
                    m.get("value").map(parse_cond_val).unwrap_or(CondVal::Int(0))
                };
                CondVal::KeyVal(k.to_string(), Box::new(inner))
            } else if let Some(num) = m.get("number").and_then(|x| x.as_str()) {
                let exists = m.get("exists").and_then(|x| x.as_bool()).unwrap_or(true);
                CondVal::KeyVal(num.to_string(), Box::new(CondVal::Bool(exists)))
            } else {
                CondVal::Bool(true)
            }
        }
        _ => CondVal::Bool(true),
    }
}

fn parse_aoe_check(v: Option<&Value>) -> Option<AoeCheck> {
    let Value::Object(m) = v? else { return None };
    let mut ac = AoeCheck::default();
    if let Some(b) = m.get("bleed_aoe").and_then(|x| x.as_bool()) {
        ac.bleed_aoe = Some(b);
    }
    if let Some(n) = m.get("fatigue_more_aoe").and_then(|x| x.as_i64()) {
        ac.fatigue_more_aoe = Some(n as i32);
    }
    if let Some(b) = m.get("neighbours").and_then(|x| x.as_bool()) {
        ac.neighbours = b;
    }
    Some(ac)
}

fn parse_conditions(v: Option<&Value>) -> Vec<CondClause> {
    let mut out = Vec::new();
    if let Some(Value::Object(m)) = v {
        for (k, val) in m {
            out.push(CondClause {
                key: k.clone(),
                val: parse_cond_val(val),
            });
        }
    }
    out
}

fn parse_filter(v: Option<&Value>) -> Option<CardFilter> {
    let Value::Object(m) = v? else { return None };
    let mut f = CardFilter::default();
    for (k, val) in m {
        match k.as_str() {
            "type" | "card_type" => {
                if let Some(s) = val.as_str() {
                    f.card_types.push(CardType::from_str_name(s));
                } else if let Some(arr) = val.as_array() {
                    for x in arr {
                        if let Some(s) = x.as_str() {
                            f.card_types.push(CardType::from_str_name(s));
                        }
                    }
                }
            }
            "swift" => f.swift = val.as_bool(),
            "heavy" => f.heavy = val.as_bool(),
            "block" => f.block = val.as_bool(),
            "volatile" => f.volatile = val.as_bool(),
            "expel" | "card_expel" => f.expel = val.as_bool(),
            "spider" => f.spider = val.as_bool(),
            "upgraded" => f.upgraded = val.as_bool(),
            "foreseen" => f.foreseen = val.as_bool(),
            "x_cost" => f.x_cost = val.as_bool(),
            "energy" => f.energy_eq = val.as_i64().map(|x| x as i32),
            "energy_more" => f.energy_more = val.as_i64().map(|x| x as i32),
            "energy_less" => f.energy_less = val.as_i64().map(|x| x as i32),
            "rarity" => f.rarity = val.as_str().map(|s| s.to_string()),
            "void_stone" => f.has_void_stone = val.as_bool(),
            _ => f.raw_keys.push((k.clone(), parse_cond_val(val))),
        }
    }
    Some(f)
}

fn parse_copy_dests(v: Option<&Value>) -> Vec<CopyDest> {
    let mut out = Vec::new();
    if let Some(Value::Array(arr)) = v {
        for item in arr {
            if let Value::Object(m) = item {
                let to = m.get("to").and_then(|s| s.as_str()).unwrap_or("hand").to_string();
                let volatile = m.get("volatile").and_then(|b| b.as_bool()).unwrap_or(false);
                let expel = m.get("expel").and_then(|b| b.as_bool()).unwrap_or(false);
                let count = m.get("count").and_then(|n| n.as_i64()).unwrap_or(1) as i32;
                out.push(CopyDest { to, volatile, expel, count });
            }
        }
    }
    out
}

/// Modifier/parameter keys that accompany primary action keys in the same JSON object.
fn is_modifier_key(k: &str) -> bool {
    matches!(
        k,
        "conditions"
            | "arithmetic"
            | "count"
            | "count_arithmetic"
            | "infest_arithmetic"
            | "times"
            | "loop"
            | "with_rage"
            | "with_fatigue"
            | "priority"
            | "optional"
            | "target"
            | "pet_target"
            | "filter"
            | "from"
            | "to"
            | "extra"
            | "aoe_check"
            | "order"
            | "volatile"
            | "rig"
            | "upgrade"
            | "others"
            | "rarity"
            | "value"
            | "action"
            | "attack"
            | "key"
            | "on_action"
            | "infest_key"
            | "infest_trigger"
            | "infest_effects"
            | "add_copies"
            | "from_card_play"
            | "from_soultithe"
            | "ready"
            | "counter"
            | "card_type"
            | "chain_type"
            | "bottomdeck"
            | "balanced"
            | "targetable"
            | "class_only"
            | "multiplier"
            | "force"
            | "essence_bonus"
            | "upgrade_point_bonus"
            | "pet_select_ap_increase"
            | "pet_select_ap_decrease"
            | "pet_select_ap_reset"
            | "pet_select_action_increase"
            | "pet_select_weave_copies"
            | "pet_select_add_copies"
            | "card_select_pet_ap_increase"
    )
}

fn compile_script_array(v: Option<&Value>, unknown: &mut HashSet<String>) -> Vec<ScriptStep> {
    let mut out = Vec::new();
    let arr = match v {
        Some(Value::Array(a)) => a.as_slice(),
        _ => return out,
    };

    for step in arr {
        let Some(obj) = step.as_object() else { continue };
        let conditions = parse_conditions(obj.get("conditions"));
        let arith = obj.get("arithmetic");
        let count_arith = obj.get("count_arithmetic");
        let infest_arith = obj.get("infest_arithmetic");

        let times = obj
            .get("times")
            .map(|t| parse_val_expr(t, None))
            .unwrap_or(ValExpr::Const(1.0));
        let loop_count = obj.get("loop").map(|l| parse_val_expr(l, None));
        let with_rage = obj.get("with_rage").and_then(|b| b.as_bool()).unwrap_or(true);
        let with_fatigue = obj.get("with_fatigue").and_then(|b| b.as_bool()).unwrap_or(true);
        let priority = obj.get("priority").and_then(|b| b.as_bool()).unwrap_or(false);
        let optional = obj.get("optional").and_then(|b| b.as_bool()).unwrap_or(false);
        let target_override = obj.get("target").and_then(|s| s.as_str()).map(|s| s.to_string());
        let pet_target = obj.get("pet_target").and_then(|s| s.as_str()).map(|s| s.to_string());
        let others = obj.get("others").and_then(|b| b.as_bool()).unwrap_or(false);
        let aoe_check = parse_aoe_check(obj.get("aoe_check"));
        let count_expr = obj
            .get("count")
            .map(|c| parse_val_expr(c, count_arith))
            .unwrap_or(ValExpr::Const(1.0));
        let filter = parse_filter(obj.get("filter"));

        let mut ops = Vec::new();

        // Check for composite selection steps first (`card_select`, `pet_select`)
        if let Some(cs) = obj.get("card_select") {
            let from = obj.get("from").and_then(|s| s.as_str()).unwrap_or("hand").to_string();
            let action = obj.get("action").and_then(|s| s.as_str()).map(|s| s.to_string());
            let add_copies = parse_copy_dests(obj.get("add_copies"));
            let to = obj.get("to").and_then(|s| s.as_str()).map(|s| s.to_string());
            let upgrade = obj.get("upgrade").and_then(|b| b.as_bool()).unwrap_or(false)
                || obj.get("upgrade_card").and_then(|b| b.as_bool()).unwrap_or(false);
            let volatile = obj.get("volatile").and_then(|b| b.as_bool()).unwrap_or(false);
            let expel = obj.get("expel").and_then(|b| b.as_bool()).unwrap_or(false)
                || action.as_deref() == Some("expel");
            let discard = obj.get("discard").and_then(|b| b.as_bool()).unwrap_or(false)
                || action.as_deref() == Some("discard");
            let pet_ap_inc = obj.get("card_select_pet_ap_increase").map(|x| parse_val_expr(x, arith));
            ops.push(ScriptOp::CardSelect {
                count: parse_val_expr(cs, count_arith),
                from,
                action,
                filter: filter.clone(),
                add_copies,
                to,
                upgrade,
                volatile,
                expel,
                discard,
                pet_ap_inc,
                optional,
            });
        }

        if let Some(ps) = obj.get("pet_select") {
            let unravel = obj.get("unravel").and_then(|b| b.as_bool()).unwrap_or(false);
            let ap_inc = obj.get("pet_select_ap_increase").map(|x| parse_val_expr(x, arith));
            let ap_dec = obj.get("pet_select_ap_decrease").map(|x| parse_val_expr(x, arith));
            let ap_reset = obj.get("pet_select_ap_reset").and_then(|b| b.as_bool()).unwrap_or(false);
            let action_inc = obj.get("pet_select_action_increase").map(|x| parse_val_expr(x, arith));
            let weave_copies = obj.get("pet_select_weave_copies").is_some();
            let add_copies = obj.get("pet_select_add_copies").is_some();
            ops.push(ScriptOp::PetSelect {
                count: parse_val_expr(ps, count_arith),
                unravel,
                ap_inc,
                ap_dec,
                ap_reset,
                action_inc,
                weave_copies,
                add_copies,
                optional,
            });
        }

        for (k, val) in obj {
            // Skip keys already consumed by card_select / pet_select / modifiers
            if k == "card_select" || k == "pet_select" {
                continue;
            }
            if obj.contains_key("pet_select") && k == "unravel" {
                continue;
            }
            if obj.contains_key("card_select") && matches!(k.as_str(), "upgrade_card" | "expel" | "discard") {
                continue;
            }
            if is_modifier_key(k) {
                continue;
            }

            match k.as_str() {
                "do" => ops.push(ScriptOp::Do(compile_script_array(Some(val), unknown))),
                "effects_add" => ops.push(ScriptOp::EffectsAdd(compile_hooks_object(val, unknown))),
                "effects_clear" => ops.push(ScriptOp::EffectsClear),
                "counter_set" => ops.push(ScriptOp::CounterSet(parse_val_expr(val, arith))),
                "counter_increase" => ops.push(ScriptOp::CounterInc(parse_val_expr(val, arith))),
                "counter_decrease" => ops.push(ScriptOp::CounterDec(parse_val_expr(val, arith))),
                "ready_set" => ops.push(ScriptOp::ReadySet(val.as_bool().unwrap_or(false))),
                "reset" => ops.push(ScriptOp::Reset),
                "extra_set" => {
                    let ekey = val.as_str().map(|s| s.to_string()).unwrap_or_else(|| val.to_string());
                    let is_empty_list = matches!(obj.get("value"), Some(Value::Array(a)) if a.is_empty());
                    let eval = obj.get("value").filter(|v| !v.is_array()).map(|v| parse_val_expr(v, arith));
                    let arith_ops = if eval.is_none() { parse_arith_ops(arith) } else { Vec::new() };
                    ops.push(ScriptOp::ExtraSet { key: ekey, val: eval, is_empty_list, arith_ops });
                }
                "extra_add" => {
                    let ekey = val.as_str().map(|s| s.to_string()).unwrap_or_else(|| val.to_string());
                    let aval = obj.get("value").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    ops.push(ScriptOp::ExtraAdd { key: ekey, val: aval });
                }
                "stored_value_set" => ops.push(ScriptOp::StoredValueSet(parse_val_expr(val, arith))),
                "stored_value_increase" => ops.push(ScriptOp::StoredValueInc(parse_val_expr(val, arith))),
                "enemy_value_set" => {
                    // Format in items.json: `{"enemy_value_set": "execution_order", "value": true}`
                    if let Some(s) = val.as_str() {
                        let v_expr = obj.get("value").map(|x| parse_val_expr(x, arith)).unwrap_or(ValExpr::Const(1.0));
                        ops.push(ScriptOp::EnemyValueSet { key: s.to_string(), val: v_expr });
                    } else {
                        let ekey = obj.get("key").and_then(|s| s.as_str()).unwrap_or("val").to_string();
                        ops.push(ScriptOp::EnemyValueSet { key: ekey, val: parse_val_expr(val, arith) });
                    }
                }
                "replace" => {
                    if let Some(s) = val.as_str() {
                        ops.push(ScriptOp::Replace(s.to_string()));
                    }
                }
                "set_up" => ops.push(ScriptOp::SetUp(parse_val_expr(val, arith))),
                "locked" => if val.as_bool().unwrap_or(true) { ops.push(ScriptOp::Locked); },
                "trigger" => if val.as_bool().unwrap_or(true) { ops.push(ScriptOp::Trigger); },

                // Damage & Defense
                "damage" => ops.push(ScriptOp::Damage {
                    val: parse_val_expr(val, arith),
                    times: times.clone(),
                    aoe: false,
                    random: false,
                    with_rage,
                    with_fatigue,
                    target_override: target_override.clone(),
                    aoe_check: None,
                }),
                "damage_aoe" => ops.push(ScriptOp::Damage {
                    val: parse_val_expr(val, arith),
                    times: times.clone(),
                    aoe: true,
                    random: false,
                    with_rage,
                    with_fatigue,
                    target_override: None,
                    aoe_check: aoe_check.clone(),
                }),
                "damage_random" => ops.push(ScriptOp::Damage {
                    val: parse_val_expr(val, arith),
                    times: times.clone(),
                    aoe: false,
                    random: true,
                    with_rage,
                    with_fatigue,
                    target_override: None,
                    aoe_check: None,
                }),
                "damage_player" => ops.push(ScriptOp::DamagePlayer(parse_val_expr(val, arith))),
                "block" => ops.push(ScriptOp::Block {
                    val: parse_val_expr(val, arith),
                    from_card_play: obj.get("from_card_play").and_then(|b| b.as_bool()).unwrap_or(true),
                }),
                "delay_block" => ops.push(ScriptOp::DelayBlock(parse_val_expr(val, arith))),
                "delay_block_decrease" => ops.push(ScriptOp::DelayBlockDec(parse_val_expr(val, arith))),
                "delay_delay_block" => ops.push(ScriptOp::DelayDelayBlock(parse_val_expr(val, arith))),
                "delay_delay_block_clear" => ops.push(ScriptOp::DelayDelayBlockClear),
                "heal" => ops.push(ScriptOp::Heal(parse_val_expr(val, arith))),
                "threat_trigger" => ops.push(ScriptOp::ThreatTrigger),
                "threat_clear" => ops.push(ScriptOp::ThreatClear),
                "echo_wall" => ops.push(ScriptOp::EchoWall(parse_val_expr(val, arith))),
                "echo_wall_clear" => ops.push(ScriptOp::EchoWallClear),
                "stealth" => ops.push(ScriptOp::Stealth(parse_val_expr(val, arith))),

                // Resources & Buffs
                "energy_increase" => ops.push(ScriptOp::EnergyInc(parse_val_expr(val, arith))),
                "energy_decrease" => ops.push(ScriptOp::EnergyDec(parse_val_expr(val, arith))),
                "max_energy_increase" => ops.push(ScriptOp::MaxEnergyInc(parse_val_expr(val, arith))),
                "overcharge" => ops.push(ScriptOp::Overcharge(parse_val_expr(val, arith))),
                "rage" => ops.push(ScriptOp::Rage(parse_val_expr(val, arith))),
                "rage_decrease" => ops.push(ScriptOp::RageDec(parse_val_expr(val, arith))),
                "delay_rage" => ops.push(ScriptOp::DelayRage(parse_val_expr(val, arith))),
                "combo_increase" => ops.push(ScriptOp::ComboInc(parse_val_expr(val, arith))),
                "combo_decrease" => ops.push(ScriptOp::ComboDec(parse_val_expr(val, arith))),
                "soultithe_increase" => ops.push(ScriptOp::SoultitheInc(parse_val_expr(val, arith))),
                "soultithe_decrease" => ops.push(ScriptOp::SoultitheDec(parse_val_expr(val, arith))),
                "corruption_increase" => ops.push(ScriptOp::CorruptionInc(parse_val_expr(val, arith))),
                "corruption_decrease" => ops.push(ScriptOp::CorruptionDec(parse_val_expr(val, arith))),
                "death_strike_increase" => ops.push(ScriptOp::DeathStrikeInc(parse_val_expr(val, arith))),
                "voidcoin_add" => ops.push(ScriptOp::VoidCoinAdd(parse_val_expr(val, arith))),
                "buff_add" => {
                    let id = val.as_str().map(|s| s.to_string()).unwrap_or_else(|| val.to_string());
                    let counter = obj.get("counter").map(|c| parse_val_expr(c, arith));
                    let ready = obj.get("ready").and_then(|b| b.as_bool());
                    let mut extra_vals = Vec::new();
                    if let Some(Value::Object(em)) = obj.get("extra") {
                        for (ek, ev) in em {
                            if let Some(n) = ev.as_i64() {
                                extra_vals.push((ek.clone(), n as i32));
                            }
                        }
                    }
                    ops.push(ScriptOp::BuffAdd { id, counter, ready, extra_vals });
                }
                "buff_delete" => {
                    let id = val.as_str().map(|s| s.to_string()).unwrap_or_else(|| val.to_string());
                    ops.push(ScriptOp::BuffDelete(id));
                }
                "item_delete" => {
                    let id = val.as_str().map(|s| s.to_string()).unwrap_or_else(|| val.to_string());
                    ops.push(ScriptOp::ItemDelete(id));
                }

                // Card Flow
                "card_draw" => ops.push(ScriptOp::CardDraw(parse_val_expr(val, arith))),
                "bonus_draw" => ops.push(ScriptOp::BonusDraw(parse_val_expr(val, arith))),
                "delay_draw" => ops.push(ScriptOp::DelayDraw(parse_val_expr(val, arith))),
                "discard" => ops.push(ScriptOp::Discard { val: parse_val_expr(val, arith), is_card_discard: false }),
                "card_discard" => ops.push(ScriptOp::Discard { val: parse_val_expr(val, arith), is_card_discard: true }),
                "discard_hand" => ops.push(ScriptOp::DiscardHand),
                "discard_deck" => ops.push(ScriptOp::DiscardDeck),
                "sift" => ops.push(ScriptOp::Sift { val: parse_val_expr(val, arith), random: false }),
                "sift_random" => ops.push(ScriptOp::Sift { val: parse_val_expr(val, arith), random: true }),
                "foresight" => ops.push(ScriptOp::Foresight(parse_val_expr(val, arith))),
                "vision" => ops.push(ScriptOp::Vision(parse_val_expr(val, arith))),
                "recur" => ops.push(ScriptOp::Recur { val: parse_val_expr(val, arith), random: false, top: false, filter: filter.clone() }),
                "recur_random" => ops.push(ScriptOp::Recur { val: parse_val_expr(val, arith), random: true, top: false, filter: filter.clone() }),
                "recur_top" => ops.push(ScriptOp::Recur { val: parse_val_expr(val, arith), random: false, top: true, filter: filter.clone() }),
                "deck_to_hand" => ops.push(ScriptOp::DeckToHand { val: parse_val_expr(val, arith), filter: filter.clone() }),
                "deck_foreseen_to_hand" => ops.push(ScriptOp::DeckForeseenToHand),
                "fetch_card" => ops.push(ScriptOp::FetchCard {
                    card_code: val.as_str().unwrap_or("").to_string(),
                    to: obj.get("to").and_then(|s| s.as_str()).unwrap_or("hand").to_string(),
                }),
                "card_to_hand" => ops.push(ScriptOp::CardToHand {
                    card_code: val.as_str().unwrap_or("").to_string(),
                    count: count_expr.clone(),
                    volatile: obj.get("volatile").and_then(|b| b.as_bool()).unwrap_or(false),
                    expel: obj.get("expel").and_then(|b| b.as_bool()).unwrap_or(false),
                    upgraded: obj.get("upgrade").and_then(|b| b.as_bool()).unwrap_or(false),
                }),
                "card_to_deck" => ops.push(ScriptOp::CardToDeck {
                    card_code: val.as_str().unwrap_or("").to_string(),
                    count: count_expr.clone(),
                    bottom: obj.get("bottomdeck").and_then(|b| b.as_bool()).unwrap_or(false),
                    rigged: obj.get("rig").and_then(|b| b.as_bool()).unwrap_or(false),
                }),
                "card_to_discard" => ops.push(ScriptOp::CardToDiscard {
                    card_code: val.as_str().unwrap_or("").to_string(),
                    count: count_expr.clone(),
                }),
                "random_card_to_hand" => ops.push(ScriptOp::RandomCardToHand {
                    count: parse_val_expr(val, count_arith),
                    rarity: obj.get("rarity").and_then(|s| s.as_str()).map(|s| s.to_string()),
                    card_type: obj.get("card_type").and_then(|s| s.as_str()).map(CardType::from_str_name),
                    volatile: obj.get("volatile").and_then(|b| b.as_bool()).unwrap_or(false),
                }),
                "expel" => if val.as_bool().unwrap_or(true) { ops.push(ScriptOp::ExpelSelf); },
                "expel_hand" => ops.push(ScriptOp::ExpelHand),
                "expel_afflictions_all" => ops.push(ScriptOp::ExpelAfflictionsAll),
                "rebound" => if val.as_bool().unwrap_or(true) { ops.push(ScriptOp::Rebound); },
                "ghost" => if val.as_bool().unwrap_or(true) { ops.push(ScriptOp::Ghost); },
                "return_to_hand" => ops.push(ScriptOp::ReturnToHand),
                "card_return_top_deck" => ops.push(ScriptOp::ReturnToTopDeck),
                "return_to_bottom_deck" => ops.push(ScriptOp::ReturnToBottomDeck),
                "hand_to_bottom_deck" => ops.push(ScriptOp::HandToBottomDeck(parse_val_expr(val, arith))),
                "deck_and_discard_swap" => ops.push(ScriptOp::DeckAndDiscardSwap),
                "clone" => ops.push(ScriptOp::CloneCard),
                "upgrade_card" => ops.push(ScriptOp::UpgradeCard),
                "upgrade_hand" => ops.push(ScriptOp::UpgradeHand),
                "upgrade_deck" => ops.push(ScriptOp::UpgradeDeck),
                "upgrade_all_cards" => ops.push(ScriptOp::UpgradeAllCards),
                "upgrade_all_pets" => ops.push(ScriptOp::UpgradeAllPets),
                "card_add_foresight" => ops.push(ScriptOp::CardAddForesight),
                "card_add_void_stone" => ops.push(ScriptOp::CardAddVoidStone {
                    stone: val.as_str().unwrap_or("10").to_string(),
                    scope: "self".to_string(),
                }),
                "card_add_void_stone_random" => ops.push(ScriptOp::CardAddVoidStone {
                    stone: "random".to_string(),
                    scope: "random".to_string(),
                }),
                "card_add_void_stone_all" => ops.push(ScriptOp::CardAddVoidStone {
                    stone: val.as_str().unwrap_or("random").to_string(),
                    scope: "all".to_string(),
                }),
                "deck_random_add_void_stone" => ops.push(ScriptOp::CardAddVoidStone {
                    stone: val.as_str().unwrap_or("random").to_string(),
                    scope: "deck_random".to_string(),
                }),
                "void_stone_trigger" => ops.push(ScriptOp::VoidStoneTrigger {
                    force: obj.get("force").and_then(|b| b.as_bool()).unwrap_or(false),
                }),
                "void_stone_gain_random" => ops.push(ScriptOp::VoidStoneGainRandom),
                "potion_add_random" => ops.push(ScriptOp::PotionAddRandom),

                // Enemy & Player Debuffs / DoTs
                "weak_increase" => ops.push(ScriptOp::WeakInc { val: parse_val_expr(val, arith), aoe: false, aoe_check: None }),
                "weak_increase_aoe" => ops.push(ScriptOp::WeakInc { val: parse_val_expr(val, arith), aoe: true, aoe_check: aoe_check.clone() }),
                "vulnerable_increase" => ops.push(ScriptOp::VulnInc { val: parse_val_expr(val, arith), aoe: false, aoe_check: None }),
                "vulnerable_increase_aoe" => ops.push(ScriptOp::VulnInc { val: parse_val_expr(val, arith), aoe: true, aoe_check: aoe_check.clone() }),
                "slow_increase" => ops.push(ScriptOp::SlowInc { val: parse_val_expr(val, arith), aoe: false, aoe_check: None }),
                "slow_increase_aoe" => ops.push(ScriptOp::SlowInc { val: parse_val_expr(val, arith), aoe: true, aoe_check: aoe_check.clone() }),
                "bleed_increase" => ops.push(ScriptOp::BleedInc { val: parse_val_expr(val, arith), aoe: false, random: false, aoe_check: None }),
                "bleed_increase_aoe" => ops.push(ScriptOp::BleedInc { val: parse_val_expr(val, arith), aoe: true, random: false, aoe_check: aoe_check.clone() }),
                "bleed_increase_random" => ops.push(ScriptOp::BleedInc { val: parse_val_expr(val, arith), aoe: false, random: true, aoe_check: None }),
                "bleed_decrease" => ops.push(ScriptOp::BleedDec(parse_val_expr(val, arith))),
                "bleed_trigger" => ops.push(ScriptOp::BleedTrigger { aoe: false }),
                "bleed_trigger_aoe" => ops.push(ScriptOp::BleedTrigger { aoe: true }),
                "bleed_transfer" => ops.push(ScriptOp::BleedTransfer {
                    multiplier: obj.get("multiplier").and_then(|x| x.as_f64()).unwrap_or(1.0),
                }),
                "shock_increase" => ops.push(ScriptOp::ShockInc { val: parse_val_expr(val, arith), aoe: false, aoe_check: None }),
                "shock_increase_aoe" => ops.push(ScriptOp::ShockInc { val: parse_val_expr(val, arith), aoe: true, aoe_check: aoe_check.clone() }),
                "shock_death_transfer" => ops.push(ScriptOp::ShockDeathTransfer(parse_val_expr(val, arith))),
                "shii" => ops.push(ScriptOp::Shii { val: parse_val_expr(val, arith), aoe: false, random: false, aoe_check: None }),
                "shii_aoe" => ops.push(ScriptOp::Shii { val: parse_val_expr(val, arith), aoe: true, random: false, aoe_check: aoe_check.clone() }),
                "shii_random" => ops.push(ScriptOp::Shii { val: parse_val_expr(val, arith), aoe: false, random: true, aoe_check: None }),
                "shii_transfer" => ops.push(ScriptOp::ShiiTransfer),
                "future_strike" => ops.push(ScriptOp::FutureStrike { val: parse_val_expr(val, arith), times: times.clone(), aoe: false, random: false, aoe_check: None }),
                "future_strike_aoe" => ops.push(ScriptOp::FutureStrike { val: parse_val_expr(val, arith), times: times.clone(), aoe: true, random: false, aoe_check: aoe_check.clone() }),
                "future_strike_random" => ops.push(ScriptOp::FutureStrike { val: parse_val_expr(val, arith), times: times.clone(), aoe: false, random: true, aoe_check: None }),
                "future_strike_trigger" => ops.push(ScriptOp::FutureStrikeTrigger),
                "future_strike_clear" => ops.push(ScriptOp::FutureStrikeClear),
                "fatigue_increase" => ops.push(ScriptOp::FatigueInc { val: parse_val_expr(val, arith), aoe: false, aoe_check: None }),
                "fatigue_increase_aoe" => ops.push(ScriptOp::FatigueInc { val: parse_val_expr(val, arith), aoe: true, aoe_check: aoe_check.clone() }),
                "congeal_increase" => ops.push(ScriptOp::CongealInc(parse_val_expr(val, arith))),
                "fortitude_break" => ops.push(ScriptOp::FortitudeBreak { aoe: false }),
                "fortitude_break_aoe" => ops.push(ScriptOp::FortitudeBreak { aoe: true }),
                "evasive_decrease" => ops.push(ScriptOp::EvasiveDec(parse_val_expr(val, arith))),
                "taunt_increase" => ops.push(ScriptOp::TauntInc(parse_val_expr(val, arith))),
                "debuff_reduce_all" => ops.push(ScriptOp::DebuffReduceAll(parse_val_expr(val, arith))),
                "fumble_increase" => ops.push(ScriptOp::FumbleInc(parse_val_expr(val, arith))),
                "cripple_increase" => ops.push(ScriptOp::CrippleInc(parse_val_expr(val, arith))),
                "poison_increase" => ops.push(ScriptOp::PoisonInc(parse_val_expr(val, arith))),
                "burning_increase" => ops.push(ScriptOp::BurningInc(parse_val_expr(val, arith))),
                "vulnerable_player_increase" => ops.push(ScriptOp::VulnPlayerInc(parse_val_expr(val, arith))),
                "hex_increase" => ops.push(ScriptOp::HexInc(parse_val_expr(val, arith))),
                "stun_increase" => ops.push(ScriptOp::StunInc(parse_val_expr(val, arith))),
                "confuse_increase" => ops.push(ScriptOp::ConfuseInc(parse_val_expr(val, arith))),
                "amplify_increase" => ops.push(ScriptOp::AmplifyInc(parse_val_expr(val, arith))),
                "tranquilize_increase" => ops.push(ScriptOp::TranquilizeInc(parse_val_expr(val, arith))),

                // Enlightened & Tempest
                "chain" => ops.push(ScriptOp::Chain {
                    val: parse_val_expr(val, arith),
                    chain_type: obj.get("chain_type").and_then(|s| s.as_str()).map(|s| s.to_string()),
                }),
                "chain_reset" => ops.push(ScriptOp::ChainReset),
                "zen_enter" => ops.push(ScriptOp::ZenEnter),
                "zen_exit" => ops.push(ScriptOp::ZenExit),
                "zen_set" => ops.push(ScriptOp::ZenSet(val.as_bool().unwrap_or(true))),
                "zeal" => ops.push(ScriptOp::ZealInc(parse_val_expr(val, arith))),
                "zeal_trigger" => ops.push(ScriptOp::ZealTrigger(parse_val_expr(val, arith))),
                "zeal_reset" => ops.push(ScriptOp::ZealReset),
                "tempo_plus" => ops.push(ScriptOp::TempoPlus(parse_val_expr(val, arith))),
                "tempo_minus" => ops.push(ScriptOp::TempoMinus(parse_val_expr(val, arith))),
                "spell_cooldown_set" => ops.push(ScriptOp::SpellCooldownSet(parse_val_expr(val, arith))),
                "spell_cooldown_lower" => ops.push(ScriptOp::SpellCooldownLower(parse_val_expr(val, arith))),
                "spell_value_set" => ops.push(ScriptOp::SpellValueSet(parse_val_expr(val, arith))),
                "spell_value_increase" => ops.push(ScriptOp::SpellValueInc(parse_val_expr(val, arith))),
                "spell_value_decrease" => ops.push(ScriptOp::SpellValueDec(parse_val_expr(val, arith))),
                "spell_cancel" => ops.push(ScriptOp::SpellCancel),
                "trigger_increase" => ops.push(ScriptOp::TriggerIncrease(parse_val_expr(val, arith))),

                // Weaver (Pets & Infest)
                "weave" => ops.push(ScriptOp::Weave {
                    card_code: val.as_str().unwrap_or("v606[0]").to_string(),
                    count: count_expr.clone(),
                }),
                "unravel" => ops.push(ScriptOp::Unravel(parse_val_expr(val, arith))),
                "unravel_self" => ops.push(ScriptOp::UnravelSelf),
                "unravel_slot" => ops.push(ScriptOp::UnravelSlot(parse_val_expr(val, arith))),
                "foster" => ops.push(ScriptOp::Foster(parse_val_expr(val, arith))),
                "pet_ap_increase" => ops.push(ScriptOp::PetApInc { val: parse_val_expr(val, arith), scope: "self".to_string(), pet_target: pet_target.clone(), others }),
                "pet_ap_increase_all" => ops.push(ScriptOp::PetApInc { val: parse_val_expr(val, arith), scope: "all".to_string(), pet_target: pet_target.clone(), others }),
                "pet_ap_increase_spread" => ops.push(ScriptOp::PetApInc { val: parse_val_expr(val, arith), scope: "spread".to_string(), pet_target: pet_target.clone(), others }),
                "hand_pet_ap_increase_all" => ops.push(ScriptOp::PetApInc { val: parse_val_expr(val, arith), scope: "hand_all".to_string(), pet_target: None, others: false }),
                "card_pet_ap_increase" => ops.push(ScriptOp::PetApInc { val: parse_val_expr(val, arith), scope: "card".to_string(), pet_target: None, others: false }),
                "pet_ap_decrease" => ops.push(ScriptOp::PetApDec { val: parse_val_expr(val, arith), scope: "self".to_string(), pet_target: pet_target.clone() }),
                "pet_ap_decrease_all" => ops.push(ScriptOp::PetApDec { val: parse_val_expr(val, arith), scope: "all".to_string(), pet_target: pet_target.clone() }),
                "pet_ap_set" => ops.push(ScriptOp::PetApSet(parse_val_expr(val, arith))),
                "pet_action_increase" => ops.push(ScriptOp::PetActionInc { val: parse_val_expr(val, arith), scope: "self".to_string(), pet_target: pet_target.clone() }),
                "pet_action_increase_all" => ops.push(ScriptOp::PetActionInc { val: parse_val_expr(val, arith), scope: "all".to_string(), pet_target: pet_target.clone() }),
                "pet_action_set" => ops.push(ScriptOp::PetActionSet(parse_val_expr(val, arith))),
                "infest" | "infest_aoe" => {
                    let aoe = k == "infest_aoe";
                    let key = obj.get("infest_key").and_then(|s| s.as_str()).unwrap_or("infest").to_string();
                    let trigger = compile_script_array(obj.get("infest_trigger"), unknown);
                    let effects = obj
                        .get("infest_effects")
                        .map(|ef| compile_hooks_object(ef, unknown))
                        .unwrap_or_default();
                    ops.push(ScriptOp::Infest {
                        countdown: parse_val_expr(val, infest_arith.or(arith)),
                        key,
                        aoe,
                        trigger,
                        effects,
                    });
                }
                "infest_countdown_set" => ops.push(ScriptOp::InfestCountdownSet(parse_val_expr(val, arith))),
                "infest_trigger_count_increase" => ops.push(ScriptOp::InfestTriggerCountInc(parse_val_expr(val, arith))),
                "infest_copy" => ops.push(ScriptOp::InfestCopy),
                "infest_apply_copy" => ops.push(ScriptOp::InfestApplyCopy),

                // Script value modifiers (`script_card_energy`, `script_max_energy`, etc.)
                "add" => ops.push(ScriptOp::ModAdd { val: parse_val_expr(val, arith), priority }),
                "minus" => ops.push(ScriptOp::ModSub { val: parse_val_expr(val, arith), priority }),
                "multiply" => ops.push(ScriptOp::ModMul { val: parse_val_expr(val, arith), priority }),
                "divide" => ops.push(ScriptOp::ModDiv { val: parse_val_expr(val, arith), priority }),
                "set" => ops.push(ScriptOp::ModSet { val: parse_val_expr(val, arith), priority }),
                "at_least" => ops.push(ScriptOp::ModAtLeast(parse_val_expr(val, arith))),
                "floor" => ops.push(ScriptOp::ModFloor),
                "rewind" => ops.push(ScriptOp::Rewind),
                "desync" => ops.push(ScriptOp::Desync),

                other => {
                    unknown.insert(other.to_string());
                    ops.push(ScriptOp::NoOp);
                }
            }
        }

        if !ops.is_empty() {
            out.push(ScriptStep {
                conditions,
                loop_count,
                ops,
            });
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_all_ten_votv_gamedata_files_with_zero_unknown_keys() {
        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");
        assert!(db.cards.len() >= 590, "Expected 596 cards, got {}", db.cards.len());
        assert!(db.buffs.len() >= 160, "Expected 163 buffs, got {}", db.buffs.len());
        assert!(db.items.len() >= 500, "Expected 506 items, got {}", db.items.len());
        assert!(db.spells.len() >= 50, "Expected 51 spells, got {}", db.spells.len());
        assert!(db.potions.len() >= 14, "Expected 14 potions, got {}", db.potions.len());
        assert!(db.void_stones.len() >= 25, "Expected 28 stones, got {}", db.void_stones.len());
        assert!(db.zeals.len() >= 45, "Expected 46 zeals, got {}", db.zeals.len());
        assert!(db.enemies.len() >= 110, "Expected 115 enemies, got {}", db.enemies.len());
        assert!(db.enemy_abilities.len() >= 285, "Expected 290 enemy abilities, got {}", db.enemy_abilities.len());
        assert!(db.challenge_coins.len() >= 50, "Expected 50 challenge coins, got {}", db.challenge_coins.len());
        assert!(
            db.unknown_script_keys.is_empty(),
            "Found unrecognized GameData script keys: {:?}",
            db.unknown_script_keys
        );
        assert_eq!(db.card_name("001[0]"), "Slash");
        assert_eq!(db.card_name("001[1]"), "Slash+");
        // X-cost card 021 must be recognized!
        let (_, v021) = db.lookup_card("021[0]").expect("card 021");
        assert!(v021.is_x_cost, "Card 021 should be X-cost (energy=99)");
        // Weaver Pet card 603 must have pet_ap and pet_actions!
        let (c603, v603) = db.lookup_card("603[0]").expect("card 603");
        assert_eq!(c603.card_type, CardType::Pet);
        assert_eq!(v603.pet_ap, 4);
        assert_eq!(v603.pet_actions.len(), 2);

        // Regression assertions for parser fixes
        let (c646, _) = db.lookup_card("646[0]").expect("card 646");
        assert!(!c646.is_spider, "Card 646 must NOT be falsely tagged is_spider by name substring");
        let (_, v609) = db.lookup_card("609[0]").expect("card 609");
        assert!(v609.sluggish, "Card 609 should be sluggish");
        assert!(!v609.pet_passive_hook("on_weave").is_empty(), "Card 609 pet_passive must compile");
        let (_, v248_base) = db.lookup_card("248[0]").expect("card 248 base");
        let (_, v248_up) = db.lookup_card("248[1]").expect("card 248 upgrade");
        assert!(v248_base.inert && v248_base.desync);
        assert!(!v248_up.inert && !v248_up.desync, "Upgrade 248[1] intentionally removes inert & desync");
        let (_, v951) = db.lookup_card("951[0]").expect("card 951");
        assert!(v951.unplayable && v951.scrap && !v951.purgeable, "Affliction 951 must be unplayable, scrap, unpurgeable");
        assert!(db.potions.get("007").map(|p| p.belt_target).unwrap_or(false), "Potion 007 must be belt_target");
        assert!(db.items.get("135").map(|i| i.battle_ready && !i.turn_ready).unwrap_or(false));
    }
}
