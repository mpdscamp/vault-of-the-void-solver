//! Pure-Rust read-only Win32 `ReadProcessMemory` bridge for Vault of the Void (GameMaker YYC).
//! Zero game files modified, zero DLL injection — reads live battle state & WELL512a PRNG directly.

use crate::gamedata::{parse_card_code, GameDb};
use crate::rng::Well512;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::c_void;
use std::fs;
use std::path::Path;

// Verified static RVAs & PE build signature in VaultoftheVoid.exe (64-bit GameMaker YYC)
pub const VERIFIED_PE_TIMESTAMP: u32 = 0x698B_4AEA;
pub const VERIFIED_PE_SIZE_OF_IMAGE: u32 = 0x0253_1000;
pub const RVA_CURRENT_ROOM: usize = 0x01F5_8690;
pub const RVA_GLOBAL_OBJ: usize = 0x0206_0A10;
pub const RVA_MAP_ARRAY: usize = 0x0206_6D68;
pub const RVA_LIST_ARRAY: usize = 0x0206_6D78;
pub const RVA_LIST_COUNT: usize = 0x0206_6D80;
pub const RVA_VAR_NAMEMAP: usize = 0x0206_9A10;
pub const RVA_RUN_ROOM: usize = 0x0237_D210;
pub const RVA_WELL_INDEX: usize = 0x0237_F488;
pub const RVA_WELL_STATE: usize = 0x0237_F490;
pub const RVA_RANDOM_SEED: usize = 0x0237_F8D0;

const PROCESS_VM_READ: u32 = 0x0010;
const PROCESS_QUERY_INFORMATION: u32 = 0x0400;
const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
const LIST_MODULES_ALL: u32 = 0x03;

#[repr(C)]
struct ProcessEntry32W {
    dw_size: u32,
    cnt_usage: u32,
    th32_process_id: u32,
    th32_default_heap_id: usize,
    th32_module_id: u32,
    cnt_threads: u32,
    th32_parent_process_id: u32,
    pc_pri_class_base: i32,
    dw_flags: u32,
    sz_exe_file: [u16; 260],
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateToolhelp32Snapshot(dwFlags: u32, th32ProcessID: u32) -> *mut c_void;
    fn Process32FirstW(hSnapshot: *mut c_void, lppe: *mut ProcessEntry32W) -> i32;
    fn Process32NextW(hSnapshot: *mut c_void, lppe: *mut ProcessEntry32W) -> i32;
    fn OpenProcess(dwDesiredAccess: u32, bInheritHandle: i32, dwProcessId: u32) -> *mut c_void;
    fn ReadProcessMemory(
        hProcess: *mut c_void,
        lpBaseAddress: *const c_void,
        lpBuffer: *mut c_void,
        nSize: usize,
        lpNumberOfBytesRead: *mut usize,
    ) -> i32;
    fn CloseHandle(hObject: *mut c_void) -> i32;
}

#[link(name = "psapi")]
extern "system" {
    fn EnumProcessModulesEx(
        hProcess: *mut c_void,
        lphModule: *mut usize,
        cb: u32,
        lpcbNeeded: *mut u32,
        dwFilterFlag: u32,
    ) -> i32;
    fn GetModuleBaseNameW(
        hProcess: *mut c_void,
        hModule: usize,
        lpBaseName: *mut u16,
        nSize: u32,
    ) -> u32;
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LiveCard {
    pub code: String,
    pub id: String,
    pub name: String,
    pub upgraded: bool,
    pub void_stone: Option<String>,
    pub energy_override: Option<i32>,
    pub purgeable: bool,
    pub unplayable: bool,
    pub stored_value: i32,
    pub pet_ap_buff: i32,
    pub foreseen: bool,
    pub rebounded: bool,
    pub volatile_card: bool,
    pub expel: bool,
    pub inert_active: bool,
    pub hand_selected: bool,
    pub x: f32,
    pub y: f32,
    pub inst_id: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LiveInfest {
    pub key: String,
    pub countdown: i32,
    pub value: i32,
    pub counter: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LiveEnemy {
    pub inst_id: i32,
    pub enemy_id: String,
    pub name: String,
    pub hp: i32,
    pub max_hp: i32,
    pub block: i32,
    pub ap: i32,
    pub frenzy: i32,
    pub weak: i32,
    pub vulnerable: i32,
    pub slow: i32,
    pub bleed: i32,
    pub shii: i32,
    pub shock: i32,
    pub future_strike: i32,
    pub fatigue: i32,
    pub congeal: i32,
    pub amplify: i32,
    pub tranquilize: i32,
    pub evasive: i32,
    pub taunt: i32,
    pub immune: bool,
    pub minion: bool,
    pub blessed_shield: i32,
    pub p_shift: i32,
    pub blood_retrieval_triggered: bool,
    pub shackled_ready: bool,
    pub passive: String,
    pub passive_val: i32,
    pub passive_counter: i32,
    pub ability_queued: String,
    pub intent_type: String,   // "attack", "buff", "debuff", "healing", "unknown"
    pub intent_dmg: i32,       // total threat this enemy will deal on its upcoming attack
    pub infests: Vec<LiveInfest>,
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LiveSpell {
    pub id: String,
    pub name: String,
    pub cooldown: i32,
    pub value: i32,
    pub ready: bool,
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LivePotion {
    pub id: String,
    pub name: String,
    pub ready: bool,
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LiveBuff {
    pub id: String,
    pub counter: i32,
    pub ready: bool,
    pub extra: String,
    pub extra_vals: Vec<(String, i32)>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LiveArtifact {
    pub id: String,
    pub counter: i32,
    pub ready: bool,
    pub extra: String,
    pub extra_vals: Vec<(String, i32)>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LivePet {
    pub slot: usize,
    pub card_code: String,
    pub card_id: String,
    pub name: String,
    pub ap: i32,
    pub base_ap: i32,
    pub actions_left: i32,
    pub max_actions: i32,
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LiveZeal {
    pub id: String,
    pub threshold: i32,
    pub triggered: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LivePetActionBtn {
    pub key: String,
    pub is_disabled: bool,
    pub needs_target: bool,
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LiveCardTile {
    pub code: String,
    pub is_interactable: bool,
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LiveVoidStoneUi {
    pub stone_id: String,
    pub count: i32,
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LiveBattleState {
    pub in_battle: bool,
    pub in_prefight: bool,
    pub room_name: String,
    pub player_class: String,
    pub floor: i32,
    pub is_elite: bool,
    pub battle_round: i32,
    pub hp: i32,
    pub max_hp: i32,
    pub energy: i32,
    pub max_energy: i32,
    pub threat: i32,
    pub block: i32,
    pub delay_block: i32,
    pub delay_delay_block: i32,
    pub rage: i32,
    pub delay_rage: i32,
    pub combo: i32,
    pub combo_max: i32,
    pub overcharge: i32,
    pub soultithe: i32,
    pub corruption: i32,
    pub death_strike: i32,
    pub echo_wall: i32,
    pub zen: bool,
    pub chain_type: String,
    pub chain_count: i32,
    pub zeal: i32,
    pub void_coins: i32,
    pub stealth: i32,
    pub amplify: i32,
    pub tranquilize: i32,
    // Player debuffs
    pub fatigue: i32,
    pub fumble: i32,
    pub cripple: i32,
    pub poison: i32,
    pub burning: i32,
    pub vulnerable_player: i32,
    pub hex: i32,
    pub stun: i32,
    pub confuse: i32,
    pub fear: i32,
    pub haunted: i32,
    pub set_up: i32,
    // Battle PRNG seed parameters (for exact Seed_Set_Battle reseeding)
    pub run_seed: i64,
    pub room_seedbump: i64,
    pub has_battle_seed: bool,
    // Draw & per-round tracking
    pub draw_per_turn: i32,
    pub bonus_draw: i32,
    pub delay_draw: i32,
    pub hand_limit: i32,
    pub cards_this_round: i32,
    pub cards_attack_this_round: i32,
    pub cards_ability_this_round: i32,
    pub cards_buff_this_round: i32,
    pub cards_pet_this_round: i32,
    pub cards_purged_this_round: i32,
    pub cards_discarded_this_round: i32,
    pub pets_woven_this_round: i32,
    pub pets_unravelled_this_round: i32,
    // Collections
    pub hand: Vec<LiveCard>,
    pub deck: Vec<String>,     // exact ordered top-to-bottom draw pile (or 20-card Battle Deck in pre-fight)!
    pub backpack: Vec<String>, // reserve cards in PLAYERRUN.backpack!
    pub loose_void_stones: Vec<String>, // unsocketed Void Stones in PLAYERRUN.void_stones!
    pub prefight_mob_name: String,
    pub prefight_enemies: Vec<LiveEnemy>,
    pub discard: Vec<String>,
    pub expel: Vec<String>,
    pub enemies: Vec<LiveEnemy>,
    pub spells: Vec<LiveSpell>,
    pub potions: Vec<LivePotion>,
    pub buffs: Vec<LiveBuff>,
    pub artifacts: Vec<LiveArtifact>,
    pub pets: Vec<LivePet>,
    pub zeals: Vec<LiveZeal>,
    pub well_state: [u32; 16],
    pub well_index: u32,
    pub well_seed: u32,
    pub screen_w: f32,
    pub screen_h: f32,
    // Active Challenge Coin & in-battle Impossible+ Instability modifiers (`PLAYERRUN.instability`)
    pub challenge_coin: String,
    pub instab_one_for_all: i32,      // 011: When enemy becomes Vulnerable, player also suffers Vulnerable 1
    pub instab_eroding_sanity: i32,   // 012: Ramping +1 threat/turn starting from turn 5/4/3 (lvl 1/2/3)
    pub instab_adaption: i32,         // 019: Starting from turn 6/5/4 (lvl 1/2/3), lower all enemy debuffs by extra 1
    pub instab_what_comes_around: i32,// 022: First reshuffle shuffles in 1/2/3 Banes
    pub what_comes_around_done: bool,
    // Live battle state machine & UI button locations for safe Autoplayer execution
    pub game_state_type: i32, // 0=PlayerBattle, 12=CardDiscard, 17=CardSelect, 22=Pet_Weave, 23=Pet_Select, -1=unknown
    pub game_state_resolving: bool,
    pub game_state_queue_len: usize,
    pub ui_disabled: bool,
    pub setting_purge_zone: bool,
    pub setting_hold_end_turn: bool,
    pub setting_click_to_play: bool,
    pub has_card_grabbing: bool,
    pub end_turn_xy: Option<[f32; 2]>,
    pub end_turn_disabled: bool,
    pub pet_action_buttons: Vec<LivePetActionBtn>,
    pub deckviewer_type: String,
    pub deckviewer_y1: f32,
    pub deckviewer_y2: f32,
    pub deckviewer_card_count: i32,
    pub deckviewer_cards: Vec<LiveCardTile>,
    pub pet_select_end_xy: Option<[f32; 2]>,
    // Live Deck Manager & Pre-Fight UI geometry for `F11` Apply Pre-Fight Suggestions
    pub dm_x1: f32,
    pub dm_x2: f32,
    pub dm_top: f32,
    pub dm_bottom: f32,
    pub dm_deck_tiles: Vec<LiveCardTile>,
    pub dm_bp_cards: Vec<LiveCardTile>,
    pub dm_void_stones: Vec<LiveVoidStoneUi>,
    pub deck_button_xy: Option<[f32; 2]>,
}

impl LiveBattleState {
    /// True when Vault of the Void is idle in `GameState_PlayerBattle` (type 0) and ready for player input.
    pub fn is_ready_for_player_action(&self) -> bool {
        self.in_battle
            && self.game_state_type == 0
            && !self.game_state_resolving
            && self.game_state_queue_len == 0
            && !self.ui_disabled
    }
}

#[derive(Debug, Clone)]
pub enum GmVal {
    Real(f64),
    Int(i64),
    Bool(bool),
    Str(String),
    Array(usize),
    Struct(usize),
    DsList(i32),
    DsMap(i32),
    Undefined,
}

impl GmVal {
    pub fn as_i32(&self) -> Option<i32> {
        match self {
            GmVal::Real(f) => Some(f.round() as i32),
            GmVal::Int(i) => Some(*i as i32),
            GmVal::Bool(b) => Some(if *b { 1 } else { 0 }),
            GmVal::Str(s) => s.trim().parse::<i32>().ok(),
            _ => None,
        }
    }
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            GmVal::Real(f) => Some(f.round() as i64),
            GmVal::Int(i) => Some(*i),
            GmVal::Bool(b) => Some(if *b { 1 } else { 0 }),
            GmVal::Str(s) => s.trim().parse::<i64>().ok(),
            _ => None,
        }
    }
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            GmVal::Real(f) => Some(*f),
            GmVal::Int(i) => Some(*i as f64),
            GmVal::Str(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            GmVal::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            GmVal::Bool(b) => Some(*b),
            GmVal::Real(f) => Some(*f > 0.5),
            GmVal::Int(i) => Some(*i != 0),
            _ => None,
        }
    }
}

pub struct VotvReader {
    handle: *mut c_void,
    pub pid: u32,
    pub base: usize,
    pub pe_timestamp: u32,
    pub pe_size_of_image: u32,
    pub rva_mismatch: bool,
    pub build_warning: Option<String>,
    pub var_names: HashMap<u32, String>,
    pub obj_names: Vec<String>,
    pub room_names: Vec<String>,
}

impl Drop for VotvReader {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { CloseHandle(self.handle) };
        }
    }
}

pub fn find_votv_pid() -> Option<u32> {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap as isize == -1 {
            return None;
        }
        let mut entry: ProcessEntry32W = std::mem::zeroed();
        entry.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
        let mut found = None;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let len = entry.sz_exe_file.iter().position(|&c| c == 0).unwrap_or(260);
                let name = String::from_utf16_lossy(&entry.sz_exe_file[..len]);
                if name.eq_ignore_ascii_case("VaultoftheVoid.exe") {
                    found = Some(entry.th32_process_id);
                    break;
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        found
    }
}

impl VotvReader {
    pub fn attach(game_dir: &Path) -> Result<Self, String> {
        let pid = find_votv_pid().ok_or_else(|| "VaultoftheVoid.exe is not running".to_string())?;
        let handle = unsafe { OpenProcess(PROCESS_VM_READ | PROCESS_QUERY_INFORMATION, 0, pid) };
        if handle.is_null() {
            return Err(format!("OpenProcess failed for PID {pid}"));
        }
        let base = find_module_base(handle, "VaultoftheVoid.exe")
            .ok_or_else(|| {
                unsafe { CloseHandle(handle) };
                "Failed to locate VaultoftheVoid.exe module base".to_string()
            })?;

        let (room_names, obj_names) = load_data_win_tables(&game_dir.join("data.win")).unwrap_or_default();

        let mut reader = Self {
            handle,
            pid,
            base,
            pe_timestamp: 0,
            pe_size_of_image: 0,
            rva_mismatch: false,
            build_warning: None,
            var_names: HashMap::new(),
            obj_names,
            room_names,
        };
        reader.inspect_pe_and_validate_rvas();
        Ok(reader)
    }

    /// Read the live `VaultoftheVoid.exe` PE header (`TimeDateStamp`, `SizeOfImage`) and verify
    /// that pinned GameMaker YYC RVAs still resolve valid global structs (`PLAYERDATA` / `PLAYERRUN`).
    /// Sets `rva_mismatch = true` if a game update shifted RVAs so Autoplay refuses to act on bad RAM.
    fn inspect_pe_and_validate_rvas(&mut self) {
        if let Some(hdr) = self.read_bytes(self.base, 0x400) {
            if hdr.len() >= 0x40 && &hdr[0..2] == b"MZ" {
                let pe = u32::from_le_bytes([hdr[0x3C], hdr[0x3D], hdr[0x3E], hdr[0x3F]]) as usize;
                if pe + 0x58 <= hdr.len() && &hdr[pe..pe + 4] == b"PE\0\0" {
                    self.pe_timestamp = u32::from_le_bytes([
                        hdr[pe + 8],
                        hdr[pe + 9],
                        hdr[pe + 10],
                        hdr[pe + 11],
                    ]);
                    self.pe_size_of_image = u32::from_le_bytes([
                        hdr[pe + 80],
                        hdr[pe + 81],
                        hdr[pe + 82],
                        hdr[pe + 83],
                    ]);
                }
            }
        }
        self.var_names = self.read_var_names();
        let pe_exact = self.pe_timestamp == VERIFIED_PE_TIMESTAMP
            && self.pe_size_of_image == VERIFIED_PE_SIZE_OF_IMAGE;
        if !pe_exact {
            let g_ptr = self.u64(self.base + RVA_GLOBAL_OBJ);
            let globals = self.read_yyobj_vars(g_ptr);
            let globals_ok = self.var_names.len() > 1000
                && (globals.contains_key("PLAYERDATA") || globals.contains_key("PLAYERRUN"));
            if !globals_ok {
                self.rva_mismatch = true;
                self.build_warning = Some(format!(
                    "Game updated (PE 0x{:08X}/0x{:X} != verified 0x{:08X}/0x{:X}) — RVAs shifted; Autoplay disabled",
                    self.pe_timestamp,
                    self.pe_size_of_image,
                    VERIFIED_PE_TIMESTAMP,
                    VERIFIED_PE_SIZE_OF_IMAGE
                ));
            } else {
                self.build_warning = Some(format!(
                    "New VaultoftheVoid.exe build (PE 0x{:08X}), RVAs verified OK",
                    self.pe_timestamp
                ));
            }
        }
    }

    pub fn is_safe_for_autoplay(&self) -> bool {
        !self.rva_mismatch
    }

    pub fn is_alive(&self) -> bool {
        self.read_bytes(self.base, 2).is_some_and(|b| b == b"MZ")
    }

    pub fn refresh_var_names_if_needed(&mut self) {
        if self.var_names.len() < 11_000 {
            let latest = self.read_var_names();
            if latest.len() > self.var_names.len() {
                self.var_names = latest;
            }
        }
    }

    fn read_bytes(&self, addr: usize, len: usize) -> Option<Vec<u8>> {
        if addr < 0x10000 || len == 0 || len > 16 * 1024 * 1024 {
            return None;
        }
        let mut buf = vec![0u8; len];
        let mut got: usize = 0;
        let ok = unsafe {
            ReadProcessMemory(
                self.handle,
                addr as *const c_void,
                buf.as_mut_ptr() as *mut c_void,
                len,
                &mut got,
            )
        };
        if ok == 0 || got == 0 {
            return None;
        }
        buf.truncate(got);
        Some(buf)
    }

    fn u32(&self, addr: usize) -> u32 {
        self.read_bytes(addr, 4)
            .and_then(|b| b.try_into().ok().map(u32::from_le_bytes))
            .unwrap_or(0)
    }

    fn i32(&self, addr: usize) -> i32 {
        self.u32(addr) as i32
    }

    fn u64(&self, addr: usize) -> usize {
        self.read_bytes(addr, 8)
            .and_then(|b| b.try_into().ok().map(u64::from_le_bytes))
            .unwrap_or(0) as usize
    }

    fn cstr(&self, addr: usize, max_len: usize) -> String {
        let Some(b) = self.read_bytes(addr, max_len) else {
            return String::new();
        };
        let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        String::from_utf8_lossy(&b[..end]).into_owned()
    }

    fn read_var_names(&self) -> HashMap<u32, String> {
        let mut out = HashMap::new();
        let map_ptr = self.u64(self.base + RVA_VAR_NAMEMAP);
        if map_ptr < 0x10000 {
            return out;
        }
        let cap = self.u32(map_ptr) as usize;
        let elems = self.u64(map_ptr + 0x10);
        if cap == 0 || cap > 200_000 || elems < 0x10000 {
            return out;
        }
        let Some(raw) = self.read_bytes(elems, cap * 24) else {
            return out;
        };
        for chunk in raw.chunks_exact(24) {
            let val = u64::from_le_bytes(chunk[0..8].try_into().unwrap());
            let key_ptr = u64::from_le_bytes(chunk[8..16].try_into().unwrap()) as usize;
            let h = u32::from_le_bytes(chunk[16..20].try_into().unwrap());
            if h != 0 && key_ptr > 0x10000 {
                let name = self.cstr(key_ptr, 80);
                if !name.is_empty() {
                    out.insert((val & 0xFFFF_FFFF) as u32, name);
                }
            }
        }
        out
    }

    fn decode_rvalue(&self, raw: &[u8]) -> GmVal {
        if raw.len() < 16 {
            return GmVal::Undefined;
        }
        let val_u64 = u64::from_le_bytes(raw[0..8].try_into().unwrap());
        let kind = u32::from_le_bytes(raw[12..16].try_into().unwrap()) & 0x00FF_FFFF;
        match kind {
            0 => GmVal::Real(f64::from_bits(val_u64)),
            1 => {
                let p = val_u64 as usize;
                if p > 0x10000 {
                    let sp = self.u64(p);
                    GmVal::Str(if sp > 0x10000 { self.cstr(sp, 128) } else { String::new() })
                } else {
                    GmVal::Str(String::new())
                }
            }
            2 => GmVal::Array(val_u64 as usize),
            6 => GmVal::Struct(val_u64 as usize),
            7 => GmVal::Int((val_u64 & 0xFFFF_FFFF) as i32 as i64),
            10 => GmVal::Int(val_u64 as i64),
            13 => GmVal::Bool(f64::from_bits(val_u64) > 0.5),
            15 => {
                let tag = val_u64 >> 32;
                let id = (val_u64 & 0xFFFF_FFFF) as i32;
                if tag == 0x0200_0001 {
                    GmVal::DsList(id)
                } else if tag == 0x0200_0002 {
                    GmVal::DsMap(id)
                } else {
                    GmVal::Int(id as i64)
                }
            }
            _ => GmVal::Undefined,
        }
    }

    fn read_yyobj_vars(&self, obj_ptr: usize) -> HashMap<String, GmVal> {
        let mut out = HashMap::new();
        if obj_ptr < 0x10000 {
            return out;
        }
        let hm_ptr = self.u64(obj_ptr + 0x48);
        if hm_ptr < 0x10000 {
            return out;
        }
        let cap = self.u32(hm_ptr) as usize;
        let elems = self.u64(hm_ptr + 0x10);
        if cap == 0 || cap > 65_536 || elems < 0x10000 {
            return out;
        }
        let Some(raw) = self.read_bytes(elems, cap * 16) else {
            return out;
        };
        for chunk in raw.chunks_exact(16) {
            let rv_ptr = u64::from_le_bytes(chunk[0..8].try_into().unwrap()) as usize;
            let key = u32::from_le_bytes(chunk[8..12].try_into().unwrap());
            let h = u32::from_le_bytes(chunk[12..16].try_into().unwrap());
            if h != 0 && rv_ptr > 0x10000 {
                if let Some(name) = self.var_names.get(&key) {
                    if let Some(rv) = self.read_bytes(rv_ptr, 16) {
                        out.insert(name.clone(), self.decode_rvalue(&rv));
                    }
                }
            }
        }
        out
    }

    fn read_array(&self, arr_ptr: usize, max_len: usize) -> Vec<GmVal> {
        if arr_ptr < 0x10000 {
            return Vec::new();
        }
        let data_ptr = self.u64(arr_ptr + 0x08);
        let len = self.u32(arr_ptr + 0x24) as usize;
        if data_ptr < 0x10000 || len == 0 || len > 50_000 {
            return Vec::new();
        }
        let n = len.min(max_len);
        let Some(raw) = self.read_bytes(data_ptr, n * 16) else {
            return Vec::new();
        };
        raw.chunks_exact(16).map(|c| self.decode_rvalue(c)).collect()
    }

    fn read_ds_list(&self, list_id: i32, max_len: usize) -> Vec<GmVal> {
        let arr = self.u64(self.base + RVA_LIST_ARRAY);
        let cnt = self.u32(self.base + RVA_LIST_COUNT) as i32;
        if arr < 0x10000 || list_id < 0 || list_id >= cnt {
            return Vec::new();
        }
        let clist = self.u64(arr + (list_id as usize) * 8);
        if clist < 0x10000 {
            return Vec::new();
        }
        let sz = self.i32(clist + 8).max(0) as usize;
        let items = self.u64(clist + 0x18);
        if sz == 0 || sz > 5000 || items < 0x10000 {
            return Vec::new();
        }
        let n = sz.min(max_len);
        let Some(raw) = self.read_bytes(items, n * 16) else {
            return Vec::new();
        };
        raw.chunks_exact(16).map(|c| self.decode_rvalue(c)).collect()
    }

    fn read_ds_map(&self, map_id: i32, max_len: usize) -> HashMap<String, GmVal> {
        let mut out = HashMap::new();
        let arr = self.u64(self.base + RVA_MAP_ARRAY);
        if arr < 0x10000 || !(0..=50_000).contains(&map_id) {
            return out;
        }
        let cmap = self.u64(arr + (map_id as usize) * 8);
        if cmap < 0x10000 {
            return out;
        }
        let tbl = self.u64(cmap);
        if tbl < 0x10000 {
            return out;
        }
        let buckets = self.u64(tbl);
        let mask = self.u32(tbl + 8) as usize;
        if buckets < 0x10000 || mask > 65_536 {
            return out;
        }
        for b in 0..=mask {
            let mut node = self.u64(buckets + b * 16);
            while node > 0x10000 && out.len() < max_len {
                let kv = self.u64(node + 0x18);
                if kv > 0x10000 {
                    if let Some(raw) = self.read_bytes(kv, 32) {
                        let k = self.decode_rvalue(&raw[0..16]);
                        let v = self.decode_rvalue(&raw[16..32]);
                        let ks = match k {
                            GmVal::Str(s) => s,
                            GmVal::Int(i) => i.to_string(),
                            GmVal::Real(f) => format!("{}", f.round() as i64),
                            _ => String::new(),
                        };
                        if !ks.is_empty() {
                            out.insert(ks, v);
                        }
                    }
                }
                node = self.u64(node + 8);
            }
        }
        out
    }

    fn read_card_list(&self, v: Option<&GmVal>) -> Vec<String> {
        let vals = match v {
            Some(GmVal::Array(p)) => self.read_array(*p, 200),
            Some(GmVal::DsList(id)) => self.read_ds_list(*id, 200),
            _ => return Vec::new(),
        };
        let mut out = Vec::new();
        for item in vals {
            match item {
                GmVal::Str(s) if !s.is_empty() => out.push(s),
                GmVal::Struct(p) => {
                    let sv = self.read_yyobj_vars(p);
                    if let Some(s) = sv
                        .get("card_number")
                        .or_else(|| sv.get("number"))
                        .or_else(|| sv.get("id"))
                        .and_then(|x| x.as_str())
                    {
                        out.push(s.to_string());
                    }
                }
                _ => {}
            }
        }
        out
    }

    pub fn read_well512(&self) -> (Well512, u32) {
        let seed = self.u32(self.base + RVA_RANDOM_SEED);
        let idx = self.u32(self.base + RVA_WELL_INDEX);
        let mut state = [0u32; 16];
        if let Some(b) = self.read_bytes(self.base + RVA_WELL_STATE, 64) {
            for i in 0..16 {
                state[i] = u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
            }
        }
        (Well512::from_live(state, idx), seed)
    }

    fn walk_active_instances(&self) -> Vec<(usize, String, i32, f32, f32)> {
        let room_ptr = self.u64(self.base + RVA_RUN_ROOM);
        if room_ptr < 0x10000 {
            return Vec::new();
        }
        let mut cur = self.u64(room_ptr + 0x88);
        let mut out = Vec::new();
        let mut guard = 0;
        while cur > 0x10000 && guard < 1024 {
            guard += 1;
            let flags = self.u32(cur + 0xB8);
            if (flags & 0x0010_0003) == 0 {
                let id = self.i32(cur + 0xBC);
                let oid = self.i32(cur + 0xC0);
                let oname = self
                    .obj_names
                    .get(oid as usize)
                    .cloned()
                    .unwrap_or_else(|| format!("obj#{oid}"));
                let (x, y) = self
                    .read_bytes(cur + 0xF4, 8)
                    .map(|b| {
                        (
                            f32::from_le_bytes(b[0..4].try_into().unwrap()),
                            f32::from_le_bytes(b[4..8].try_into().unwrap()),
                        )
                    })
                    .unwrap_or((0.0, 0.0));
                out.push((cur, oname, id, x, y));
            }
            cur = self.u64(cur + 0x1A0);
        }
        out
    }

    /// Read a complete live battle snapshot from `VaultoftheVoid.exe` RAM.
    pub fn snapshot(&self, db: &GameDb) -> LiveBattleState {
        let (well, seed) = self.read_well512();
        let room_id = self.i32(self.base + RVA_CURRENT_ROOM);
        let room_name = self
            .room_names
            .get(room_id as usize)
            .cloned()
            .unwrap_or_else(|| format!("room#{room_id}"));

        let g_ptr = self.u64(self.base + RVA_GLOBAL_OBJ);
        let gvars = self.read_yyobj_vars(g_ptr);
        let insts = self.walk_active_instances();
        let has_prefight_obj = room_name == "rm_prefight"
            || room_name == "rm_deckmanager"
            || room_name == "rm_thevault_preview"
            || insts
                .iter()
                .any(|(_, n, _, _, _)| n == "obj_prefight_ini" || n == "obj_deckmanager_ini");
        let has_battle_obj = !has_prefight_obj
            && (room_name == "rm_battle"
                || insts
                    .iter()
                    .any(|(_, n, _, _, _)| n == "obj_battle_ini" || n == "obj_card_battle"));

        let mut battle_vars = HashMap::new();
        for (ptr, name, _, _, _) in &insts {
            if name == "obj_battle_ini" {
                battle_vars = self.read_yyobj_vars(*ptr);
                break;
            }
        }
        // GameMaker battle instances live in GUI coordinates (`gui_width` x `gui_height`, usually 1920x1080)
        let screen_w = battle_vars
            .get("gui_width")
            .or_else(|| gvars.get("gui_width"))
            .or_else(|| gvars.get("DISPLAY_WIDTH"))
            .and_then(|v| v.as_i32())
            .filter(|&w| w >= 320)
            .unwrap_or(1920) as f32;
        let screen_h = battle_vars
            .get("gui_height")
            .or_else(|| gvars.get("gui_height"))
            .or_else(|| gvars.get("DISPLAY_HEIGHT"))
            .and_then(|v| v.as_i32())
            .filter(|&h| h >= 200)
            .unwrap_or(1080) as f32;

        let mut st = LiveBattleState {
            in_battle: has_battle_obj,
            in_prefight: has_prefight_obj,
            room_name,
            player_class: "hidden".to_string(),
            floor: 1,
            battle_round: 1,
            hp: 40,
            max_hp: 40,
            energy: 3,
            max_energy: 3,
            combo_max: 1,
            draw_per_turn: 5,
            hand_limit: 9,
            well_state: well.state,
            well_index: well.index,
            well_seed: seed,
            screen_w,
            screen_h,
            game_state_type: -1,
            setting_purge_zone: true,
            ..Default::default()
        };

        if !has_battle_obj && !has_prefight_obj {
            return st;
        }

        // Read live GameState machine from `obj_battle_ini` so Autoplayer never acts mid-animation or during enemy turn!
        if let Some(GmVal::Struct(gs_ptr)) = battle_vars.get("gameState") {
            let gs_vars = self.read_yyobj_vars(*gs_ptr);
            st.game_state_type = gs_vars.get("type").and_then(|v| v.as_i32()).unwrap_or(-1);
        }
        st.game_state_resolving = battle_vars
            .get("resolving")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let q1 = match battle_vars.get("gameStateQueue") {
            Some(GmVal::Array(ap)) => self.read_array(*ap, 64).len(),
            _ => 0,
        };
        let q2 = match battle_vars.get("gameStateDerivativeQueue") {
            Some(GmVal::Array(ap)) => self.read_array(*ap, 64).len(),
            _ => 0,
        };
        st.game_state_queue_len = q1 + q2;
        let disabled_layer = battle_vars
            .get("disabled_layer")
            .or_else(|| gvars.get("UI_DISABLE"))
            .and_then(|v| v.as_i32())
            .unwrap_or(0);
        st.ui_disabled = disabled_layer > 0;
        st.has_card_grabbing = battle_vars
            .get("card_grabbing")
            .and_then(|v| v.as_i32())
            .is_some_and(|id| id > 0);

        // Read `PLAYERDATA.user_settings.{purge_zone, hold_end_turn, click_to_play}` for exact input compatibility
        if let Some(GmVal::Struct(pd_ptr)) = gvars.get("PLAYERDATA") {
            let pd_vars = self.read_yyobj_vars(*pd_ptr);
            if let Some(GmVal::Struct(us_ptr)) = pd_vars.get("user_settings") {
                let us_vars = self.read_yyobj_vars(*us_ptr);
                if let Some(pz) = us_vars.get("purge_zone").and_then(|v| v.as_bool()) {
                    st.setting_purge_zone = pz;
                }
                if let Some(het) = us_vars.get("hold_end_turn").and_then(|v| v.as_bool()) {
                    st.setting_hold_end_turn = het;
                }
                if let Some(ctp) = us_vars.get("click_to_play").and_then(|v| v.as_bool()) {
                    st.setting_click_to_play = ctp;
                }
            }
        }

        // 1. Inspect obj_battle_ini, global.PLAYERRUN, and global.ROOM for exact live stats & battle seed
        let pr_vars = match gvars.get("PLAYERRUN") {
            Some(GmVal::Struct(p)) => self.read_yyobj_vars(*p),
            _ => HashMap::new(),
        };
        let room_vars = match gvars.get("ROOM") {
            Some(GmVal::Struct(p)) => self.read_yyobj_vars(*p),
            _ => HashMap::new(),
        };
        let room_data_vars = match room_vars.get("data") {
            Some(GmVal::Struct(p)) => self.read_yyobj_vars(*p),
            _ => HashMap::new(),
        };
        if let Some(rs) = pr_vars.get("seed").and_then(|v| v.as_i64()) {
            st.run_seed = rs;
            st.has_battle_seed = true;
        }
        st.room_seedbump = room_data_vars
            .get("seedbump")
            .or_else(|| room_vars.get("seedbump"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0);

        // Resolve `player` struct (either on obj_battle_ini or PLAYERRUN)
        let player_vars = match battle_vars.get("player").or_else(|| pr_vars.get("player")) {
            Some(GmVal::Struct(p)) => self.read_yyobj_vars(*p),
            _ => HashMap::new(),
        };

        let get_stat = |keys: &[&str], def: i32| -> i32 {
            for k in keys {
                if let Some(v) = player_vars.get(*k).and_then(|x| x.as_i32()) {
                    return v;
                }
                if let Some(v) = battle_vars.get(*k).and_then(|x| x.as_i32()) {
                    return v;
                }
                if let Some(v) = pr_vars.get(*k).and_then(|x| x.as_i32()) {
                    return v;
                }
            }
            def
        };
        let get_str = |keys: &[&str], def: &str| -> String {
            for k in keys {
                if let Some(s) = player_vars.get(*k).and_then(|x| x.as_str()) {
                    if !s.is_empty() { return s.to_string(); }
                }
                if let Some(s) = battle_vars.get(*k).and_then(|x| x.as_str()) {
                    if !s.is_empty() { return s.to_string(); }
                }
                if let Some(s) = pr_vars.get(*k).and_then(|x| x.as_str()) {
                    if !s.is_empty() { return s.to_string(); }
                }
            }
            def.to_string()
        };

        // Verified YYC field names: hp_current, energy_current, combo_current, confusion, etc.
        st.player_class = get_str(&["class", "player_class"], "hidden").to_lowercase();
        st.floor = get_stat(&["current_floor", "floor"], 1).max(1);
        st.is_elite = get_stat(&["elite_fight", "is_elite"], 0) != 0
            || room_data_vars
                .get("type")
                .and_then(|v| v.as_str())
                .map(|s| s.eq_ignore_ascii_case("elite"))
                .unwrap_or(false);
        st.battle_round = get_stat(&["battle_round", "round", "turn"], 1).max(1);
        st.hp = get_stat(&["hp_current", "hp", "health", "player_hp"], 40);
        st.max_hp = get_stat(&["hp_max", "max_hp", "health_max"], st.hp.max(40));
        st.energy = get_stat(&["energy_current", "energy", "current_energy"], 3);
        st.max_energy = get_stat(&["energy_max", "max_energy"], 3);
        st.threat = get_stat(&["threat", "player_threat"], 0);
        // NOTE: In Vault of the Void, Block immediately subtracts from `player.threat` in `Block_Increase`;
        // `block` is a counter/stat, NOT an unapplied shield. Leave `st.block = 0` to prevent double-subtraction.
        st.block = 0;
        st.delay_block = get_stat(&["delay_block"], 0);
        st.delay_delay_block = get_stat(&["delay_delay_block"], 0);
        st.rage = get_stat(&["rage"], 0);
        st.delay_rage = get_stat(&["delay_rage", "rage_delay"], 0);
        st.combo = get_stat(&["combo_current", "combo"], 0);
        st.combo_max = get_stat(&["combo_max"], 1).max(1);
        st.overcharge = get_stat(&["overcharge"], 0);
        st.soultithe = get_stat(&["soultithe"], 0);
        st.corruption = get_stat(&["corruption"], 0);
        st.death_strike = get_stat(&["death_strike"], 0);
        st.echo_wall = get_stat(&["echo_wall"], 0);
        st.zen = get_stat(&["zen"], 0) != 0;
        st.chain_type = get_str(&["chain_type"], "");
        st.chain_count = get_stat(&["chain_count"], 0);
        st.zeal = get_stat(&["zeal"], 0);
        st.void_coins = get_stat(&["void_coins", "voidcoin", "void_coin", "void_points"], 0);
        st.stealth = get_stat(&["stealth"], 0);
        st.amplify = 0;
        st.tranquilize = 0;
        st.fatigue = get_stat(&["fatigue"], 0);
        st.fumble = get_stat(&["fumble"], 0);
        st.cripple = get_stat(&["cripple"], 0);
        st.poison = get_stat(&["poison"], 0);
        st.burning = get_stat(&["burning"], 0);
        st.vulnerable_player = get_stat(&["vulnerable", "player_vulnerable"], 0);
        st.hex = get_stat(&["hex"], 0);
        st.stun = get_stat(&["stun"], 0);
        st.confuse = get_stat(&["confusion", "confuse"], 0);
        st.fear = get_stat(&["fear"], 0);
        st.haunted = get_stat(&["haunted"], 0);
        st.set_up = get_stat(&["set_up"], 0);
        st.draw_per_turn = get_stat(&["card_draw", "draw_amount", "draw"], 5).clamp(1, 10);
        st.bonus_draw = get_stat(&["bonus_draw"], 0);
        st.delay_draw = get_stat(&["delay_draw"], 0);
        st.cards_this_round = get_stat(&["cards_this_round"], 0);
        st.cards_attack_this_round = get_stat(&["cards_attack_this_round"], 0);
        st.cards_ability_this_round = get_stat(&["cards_ability_this_round"], 0);
        st.cards_buff_this_round = get_stat(&["cards_buff_this_round"], 0);
        st.cards_pet_this_round = get_stat(&["cards_pet_this_round"], 0);
        st.cards_purged_this_round = get_stat(&["cards_purged_this_round"], 0);
        st.cards_discarded_this_round = get_stat(&["cards_discarded_this_round"], 0);
        st.pets_woven_this_round = get_stat(&["pets_woven_this_round"], 0);
        st.pets_unravelled_this_round = get_stat(&["pets_unravelled_this_round"], 0);
        st.what_comes_around_done = get_stat(&["what_comes_around"], 0) != 0;
        st.challenge_coin = pr_vars
            .get("challenge_coin")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if let Some(GmVal::Struct(ip)) = pr_vars.get("instability") {
            let iv = self.read_yyobj_vars(*ip);
            st.instab_one_for_all = iv.get("011").and_then(|v| v.as_i32()).unwrap_or(0).max(0);
            st.instab_eroding_sanity = iv.get("012").and_then(|v| v.as_i32()).unwrap_or(0).max(0);
            st.instab_adaption = iv.get("019").and_then(|v| v.as_i32()).unwrap_or(0).max(0);
            st.instab_what_comes_around = iv.get("022").and_then(|v| v.as_i32()).unwrap_or(0).max(0);
        }

        // Helper to decode `extra` field (which can be a string or a struct of key->int like `{energy_spent: 0}`)
        let read_extra = |sv: &HashMap<String, GmVal>| -> (String, Vec<(String, i32)>) {
            match sv.get("extra") {
                Some(GmVal::Str(s)) => (s.clone(), Vec::new()),
                Some(GmVal::Struct(ep)) => {
                    let ev = self.read_yyobj_vars(*ep);
                    let mut pairs: Vec<(String, i32)> = ev
                        .into_iter()
                        .filter_map(|(k, v)| v.as_i32().map(|i| (k, i)))
                        .collect();
                    pairs.sort_by(|a, b| a.0.cmp(&b.0));
                    (String::new(), pairs)
                }
                Some(other) => (
                    other.as_i32().map(|i| i.to_string()).unwrap_or_default(),
                    Vec::new(),
                ),
                None => (String::new(), Vec::new()),
            }
        };

        // 1b. Read ALL active battle buffs (`battle_buff_ids` + `battle_buff_states` + `player.buffs` + `obj_buff`)
        let mut buff_map: HashMap<String, LiveBuff> = HashMap::new();
        if let Some(GmVal::Struct(sp)) = battle_vars.get("battle_buff_states").or_else(|| player_vars.get("battle_buff_states")) {
            let sv = self.read_yyobj_vars(*sp);
            for (bid, bval) in sv {
                let mut lb = LiveBuff { id: bid.clone(), counter: 1, ready: true, extra: String::new(), extra_vals: Vec::new() };
                if let GmVal::Struct(bs) = bval {
                    let bsv = self.read_yyobj_vars(bs);
                    lb.counter = bsv.get("counter").and_then(|x| x.as_i32()).unwrap_or(1);
                    lb.ready = bsv.get("ready").and_then(|x| x.as_bool()).unwrap_or(true);
                    let (es, ev) = read_extra(&bsv);
                    lb.extra = es;
                    lb.extra_vals = ev;
                } else if let Some(c) = bval.as_i32() {
                    lb.counter = c;
                }
                buff_map.insert(bid, lb);
            }
        }
        if let Some(GmVal::Array(ap)) = battle_vars.get("battle_buff_ids").or_else(|| player_vars.get("battle_buff_ids")) {
            for item in self.read_array(*ap, 128) {
                if let GmVal::Str(bid) = item {
                    buff_map.entry(bid.clone()).or_insert(LiveBuff { id: bid, counter: 1, ready: true, extra: String::new(), extra_vals: Vec::new() });
                }
            }
        }
        if let Some(GmVal::Struct(bp)) = player_vars.get("buffs") {
            for (bid, bval) in self.read_yyobj_vars(*bp) {
                let c = bval.as_i32().unwrap_or(1);
                if c != 0 {
                    buff_map.entry(bid.clone()).or_insert(LiveBuff { id: bid, counter: c, ready: true, extra: String::new(), extra_vals: Vec::new() });
                }
            }
        } else if let Some(GmVal::DsMap(mid)) = player_vars.get("buffs") {
            for (bid, bval) in self.read_ds_map(*mid, 128) {
                let c = bval.as_i32().unwrap_or(1);
                if c != 0 {
                    buff_map.entry(bid.clone()).or_insert(LiveBuff { id: bid, counter: c, ready: true, extra: String::new(), extra_vals: Vec::new() });
                }
            }
        }
        for (ptr, name, _, _, _) in &insts {
            if name == "obj_buff" {
                let iv = self.read_yyobj_vars(*ptr);
                if let Some(bid) = iv.get("buff_number").and_then(|v| v.as_str()) {
                    let mut lb = LiveBuff { id: bid.to_string(), counter: 1, ready: true, extra: String::new(), extra_vals: Vec::new() };
                    if let Some(GmVal::Struct(bs)) = iv.get("buff_state") {
                        let bsv = self.read_yyobj_vars(*bs);
                        lb.counter = bsv.get("counter").and_then(|x| x.as_i32()).unwrap_or(1);
                        lb.ready = bsv.get("ready").and_then(|x| x.as_bool()).unwrap_or(true);
                        let (es, ev) = read_extra(&bsv);
                        lb.extra = es;
                        lb.extra_vals = ev;
                    }
                    buff_map.insert(bid.to_string(), lb);
                }
            }
        }
        if let Some(b) = buff_map.get("005") { st.rage = st.rage.max(b.counter); }
        if let Some(b) = buff_map.get("011") { st.delay_block = st.delay_block.max(b.counter); }
        if let Some(b) = buff_map.get("022") { st.overcharge = st.overcharge.max(b.counter); }
        if let Some(b) = buff_map.get("026") { st.confuse = st.confuse.max(b.counter); }
        st.buffs = buff_map.into_values().collect();
        st.buffs.sort_by(|a, b| a.id.cmp(&b.id));

        // 1c. Read ALL active Artifacts / Perks / Instabilities / Challenge Coin items (`PLAYERRUN.artifacts` + `artifact_states` + `obj_item`)
        let mut art_map: HashMap<String, LiveArtifact> = HashMap::new();
        let art_states_vars = match pr_vars.get("artifact_states") {
            Some(GmVal::Struct(sp)) => self.read_yyobj_vars(*sp),
            _ => HashMap::new(),
        };
        if let Some(GmVal::Array(ap)) = pr_vars.get("artifacts") {
            for item in self.read_array(*ap, 256) {
                if let GmVal::Str(aid) = item {
                    let mut la = LiveArtifact { id: aid.clone(), counter: 0, ready: true, extra: String::new(), extra_vals: Vec::new() };
                    if let Some(GmVal::Struct(st_p)) = art_states_vars.get(&aid) {
                        let sv = self.read_yyobj_vars(*st_p);
                        la.counter = sv.get("counter").and_then(|x| x.as_i32()).unwrap_or(0);
                        la.ready = sv.get("ready").and_then(|x| x.as_bool()).unwrap_or(true);
                        let (es, ev) = read_extra(&sv);
                        la.extra = es;
                        la.extra_vals = ev;
                    }
                    art_map.insert(aid, la);
                }
            }
        }
        for (ptr, name, _, _, _) in &insts {
            if name == "obj_item" {
                let iv = self.read_yyobj_vars(*ptr);
                if let Some(aid) = iv.get("itemNumber").and_then(|v| v.as_str()) {
                    let mut la = LiveArtifact { id: aid.to_string(), counter: 0, ready: true, extra: String::new(), extra_vals: Vec::new() };
                    if let Some(GmVal::Struct(st_p)) = art_states_vars.get(aid) {
                        let sv = self.read_yyobj_vars(*st_p);
                        la.counter = sv.get("counter").and_then(|x| x.as_i32()).unwrap_or(0);
                        la.ready = sv.get("ready").and_then(|x| x.as_bool()).unwrap_or(true);
                        let (es, ev) = read_extra(&sv);
                        la.extra = es;
                        la.extra_vals = ev;
                    }
                    art_map.entry(aid.to_string()).or_insert(la);
                }
            }
        }
        st.artifacts = art_map.into_values().collect();
        st.artifacts.sort_by(|a, b| a.id.cmp(&b.id));

        // Build inst_id -> (ptr, x, y) map for resolving instance-referenced pets
        let inst_by_id: HashMap<i32, (usize, f32, f32)> = insts
            .iter()
            .map(|(ptr, _, id, x, y)| (*id, (*ptr, *x, *y)))
            .collect();

        // 1d. Read active Weaver Pets (`player.pets` as structs or instance IDs, plus `obj_card_battle` with `pet_is_on_board`)
        let mut pet_coords: Vec<(f32, f32)> = Vec::new();
        for (_, name, _, x, y) in &insts {
            if name == "obj_pet_slot" || name == "obj_button_pet_action" {
                pet_coords.push((*x, *y));
            }
        }
        pet_coords.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let mut pet_inst_ids: Vec<i32> = Vec::new();
        if let Some(GmVal::Array(pp)) = player_vars.get("pets").or_else(|| battle_vars.get("pets")) {
            for (slot, pval) in self.read_array(*pp, 10).into_iter().enumerate() {
                let resolved_ptr = match pval {
                    GmVal::Struct(ps) => Some((ps, None)),
                    GmVal::Int(id) => inst_by_id.get(&(id as i32)).map(|&(ptr, x, y)| (ptr, Some((id as i32, x, y)))),
                    GmVal::Real(f) => inst_by_id.get(&(f.round() as i32)).map(|&(ptr, x, y)| (ptr, Some((f.round() as i32, x, y)))),
                    _ => None,
                };
                let Some((ps, inst_info)) = resolved_ptr else { continue };
                if let Some((iid, _, _)) = inst_info {
                    pet_inst_ids.push(iid);
                }
                let pv = self.read_yyobj_vars(ps);
                let code = pv
                    .get("card_number")
                    .or_else(|| pv.get("number"))
                    .or_else(|| pv.get("card"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if code.is_empty() {
                    continue;
                }
                let parsed = parse_card_code(&code);
                let default_ap = db.lookup_card(&code).map(|(_, v)| v.pet_ap).unwrap_or(1);
                // Verified YYC field names: pet_ap_current, pet_ap_base, pet_action_count
                let ap = pv
                    .get("pet_ap_current")
                    .or_else(|| pv.get("ap"))
                    .or_else(|| pv.get("pet_ap"))
                    .and_then(|v| v.as_i32())
                    .unwrap_or(default_ap);
                let base_ap = pv
                    .get("pet_ap_base")
                    .or_else(|| pv.get("base_ap"))
                    .and_then(|v| v.as_i32())
                    .unwrap_or(default_ap);
                let actions_left = pv
                    .get("pet_action_count")
                    .or_else(|| pv.get("actions"))
                    .and_then(|v| v.as_i32())
                    .unwrap_or(1);
                let max_actions = pv
                    .get("max_actions")
                    .and_then(|v| v.as_i32())
                    .unwrap_or(actions_left.max(1));
                let (px, py) = inst_info
                    .map(|(_, x, y)| (x, y))
                    .or_else(|| pet_coords.get(slot).copied())
                    .unwrap_or((360.0 + slot as f32 * 110.0, 620.0));
                st.pets.push(LivePet {
                    slot,
                    card_code: code.clone(),
                    card_id: parsed.id,
                    name: db.card_name(&code),
                    ap,
                    base_ap,
                    actions_left,
                    max_actions,
                    x: px,
                    y: py,
                });
            }
        }

        // 1e. Read equipped Tempest Zeal powers (`zeal_3/5/7/10` + `zeal_triggered`, falling back to `zeal_stats`)
        let zeal_trig_vars = match player_vars.get("zeal_triggered").or_else(|| battle_vars.get("zeal_triggered")) {
            Some(GmVal::Struct(sp)) => self.read_yyobj_vars(*sp),
            _ => HashMap::new(),
        };
        let zeal_trig_arr: Vec<String> = match player_vars.get("zeal_triggered").or_else(|| battle_vars.get("zeal_triggered")) {
            Some(GmVal::Array(ap)) => self
                .read_array(*ap, 16)
                .into_iter()
                .filter_map(|v| match v {
                    GmVal::Str(s) => Some(s),
                    other => other.as_i32().map(|i| i.to_string()),
                })
                .collect(),
            _ => Vec::new(),
        };
        for &(zkey, thr) in &[("zeal_3", 3), ("zeal_5", 5), ("zeal_7", 7), ("zeal_10", 10)] {
            let zid = get_str(&[zkey], "");
            if !zid.is_empty() && zid != "none" && zid != "0" {
                let trig = zeal_trig_vars
                    .get(zkey)
                    .or_else(|| zeal_trig_vars.get(&zid))
                    .and_then(|v| v.as_bool())
                    .unwrap_or_else(|| {
                        zeal_trig_arr.iter().any(|x| x == zkey || x == &zid || x == &thr.to_string())
                            || st.zeal >= thr
                    });
                st.zeals.push(LiveZeal {
                    id: zid,
                    threshold: thr,
                    triggered: trig,
                });
            }
        }
        if st.zeals.is_empty() {
            if let Some(GmVal::Array(zp)) = player_vars.get("zeal_stats").or_else(|| pr_vars.get("zeal_stats")) {
                let thresholds = [3, 5, 7, 10];
                for (idx, zval) in self.read_array(*zp, 8).into_iter().enumerate() {
                    let threshold = *thresholds.get(idx).unwrap_or(&10);
                    match zval {
                        GmVal::Str(zid) if !zid.is_empty() => {
                            st.zeals.push(LiveZeal { id: zid, threshold, triggered: st.zeal >= threshold });
                        }
                        GmVal::Struct(zs) => {
                            let zv = self.read_yyobj_vars(zs);
                            if let Some(zid) = zv.get("id").or_else(|| zv.get("zeal")).or_else(|| zv.get("number")).and_then(|v| v.as_str()) {
                                let trig = zv.get("triggered").and_then(|v| v.as_bool()).unwrap_or(st.zeal >= threshold);
                                let thr = zv.get("threshold").and_then(|v| v.as_i32()).unwrap_or(threshold);
                                st.zeals.push(LiveZeal { id: zid.to_string(), threshold: thr, triggered: trig });
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        // Exact ordered Deck, Backpack, Loose Void Stones, Discard, Expel piles
        st.deck = self.read_card_list(battle_vars.get("deck").or_else(|| pr_vars.get("deck")));
        st.backpack = self.read_card_list(pr_vars.get("backpack"));
        if let Some(GmVal::Array(vsp)) = pr_vars.get("void_stones") {
            st.loose_void_stones = self
                .read_array(*vsp, 64)
                .into_iter()
                .filter_map(|v| match v {
                    GmVal::Str(s) if !s.is_empty() && s != "0" && s != "none" => Some(s),
                    other => other.as_i32().filter(|&i| i > 0).map(|i| i.to_string()),
                })
                .collect();
        }
        st.discard = self.read_card_list(battle_vars.get("discard").or_else(|| pr_vars.get("discard")));
        st.expel = self.read_card_list(battle_vars.get("expel").or_else(|| pr_vars.get("expel")));

        // 2. Live Hand cards (and any board pets not already in `player.pets`) from `obj_card_battle` instances
        // Track exact `obj_battle_ini.hand` instance IDs so tooltips / played / mid-animation cards are never included!
        let mut live_hand_ids: std::collections::HashSet<i32> = std::collections::HashSet::new();
        if let Some(GmVal::Array(hp)) = battle_vars.get("hand") {
            for item in self.read_array(*hp, 32) {
                if let Some(iid) = item.as_i32() {
                    if iid > 0 {
                        live_hand_ids.insert(iid);
                    }
                }
            }
        }
        for (ptr, name, id, x, y) in &insts {
            if name != "obj_card_battle" {
                continue;
            }
            let iv = self.read_yyobj_vars(*ptr);
            if iv.get("is_tooltip_card").and_then(|v| v.as_bool()).unwrap_or(false) {
                continue;
            }
            let Some(mut code) = iv
                .get("card_number")
                .or_else(|| iv.get("number"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
            else {
                continue;
            };
            // Check if this `obj_card_battle` is actually a woven Pet sitting on the board!
            let is_board_pet = iv.get("pet_is_on_board").and_then(|v| v.as_bool()).unwrap_or(false);
            if is_board_pet {
                if !pet_inst_ids.contains(id) {
                    let parsed = parse_card_code(&code);
                    let default_ap = db.lookup_card(&code).map(|(_, v)| v.pet_ap).unwrap_or(1);
                    let ap = iv.get("pet_ap_current").or_else(|| iv.get("pet_ap")).and_then(|v| v.as_i32()).unwrap_or(default_ap);
                    let base_ap = iv.get("pet_ap_base").and_then(|v| v.as_i32()).unwrap_or(default_ap);
                    let actions_left = iv.get("pet_action_count").and_then(|v| v.as_i32()).unwrap_or(1);
                    let slot = st.pets.len();
                    st.pets.push(LivePet {
                        slot,
                        card_code: code.clone(),
                        card_id: parsed.id,
                        name: db.card_name(&code),
                        ap,
                        base_ap,
                        actions_left,
                        max_actions: actions_left.max(1),
                        x: *x,
                        y: *y,
                    });
                }
                continue;
            }
            // Skip played/purged cards & cards no longer in `obj_battle_ini.hand`!
            if iv.get("played").and_then(|v| v.as_bool()).unwrap_or(false)
                || iv.get("purged").and_then(|v| v.as_bool()).unwrap_or(false)
            {
                continue;
            }
            if !live_hand_ids.is_empty() && !live_hand_ids.contains(id) {
                continue;
            }
            if let Some(ctp) = iv.get("click_to_play").and_then(|v| v.as_bool()) {
                st.setting_click_to_play = ctp;
            }
            if let Some(cs) = iv.get("state").and_then(|v| v.as_str()) {
                let cl = cs.to_lowercase();
                if !cl.is_empty() && !cl.contains("hand") && !cl.contains("idle") && !cl.contains("select") && !cl.contains("hover") {
                    continue;
                }
            }
            let mut parsed = parse_card_code(&code);
            // Respect dynamic in-battle upgrade / void stone fields on `obj_card_base`!
            if let Some(true) = iv.get("card_upgraded").and_then(|v| v.as_bool()) {
                if !parsed.upgraded {
                    parsed.upgraded = true;
                    code = if let Some(ref st_id) = parsed.void_stone {
                        format!("{}[1]{st_id}", parsed.id)
                    } else {
                        format!("{}[1]", parsed.id)
                    };
                }
            }
            if parsed.void_stone.is_none() {
                if let Some(vs_str) = iv.get("card_void_stone").and_then(|v| v.as_str()) {
                    if !vs_str.is_empty() && vs_str != "0" && vs_str != "none" {
                        parsed.void_stone = Some(vs_str.to_string());
                    }
                }
            }
            let cname = db.card_name(&code);
            // Prefer live `card_energy_current` (includes Zen -1, Hex +1, Foreseen, random energy, artifacts!)
            let energy_ov = iv
                .get("card_energy_current")
                .or_else(|| iv.get("card_energy"))
                .or_else(|| iv.get("energy"))
                .and_then(|v| v.as_i32());
            // Use `obj_card_battle.boundry` `[x1, y1, x2, y2]` center when valid so hover/click lands dead-center
            // inside the exact `point_in_rectangle` hitbox checked by `obj_card_battle_Step_0`!
            let (mut card_x, mut card_y) = (*x, *y);
            if let Some(GmVal::Array(bp)) = iv.get("boundry") {
                let bvals = self.read_array(*bp, 4);
                if bvals.len() >= 4 {
                    if let (Some(bx1), Some(by1), Some(bx2), Some(by2)) = (
                        bvals[0].as_f64(),
                        bvals[1].as_f64(),
                        bvals[2].as_f64(),
                        bvals[3].as_f64(),
                    ) {
                        if bx2 > bx1 + 10.0 && by2 > by1 + 10.0 {
                            card_x = (((bx1 + bx2) * 0.5) as f32).clamp(24.0, st.screen_w - 24.0);
                            let vis_y2 = (by2 as f32).min(st.screen_h - 12.0);
                            card_y = (((by1 as f32) + vis_y2) * 0.5).clamp(24.0, st.screen_h - 24.0);
                        }
                    }
                }
            }
            let stored_value = iv.get("stored_value").and_then(|v| v.as_i32()).unwrap_or(0);
            let pet_ap_buff = iv.get("pet_ap_buff").and_then(|v| v.as_i32()).unwrap_or(0);
            // Verified YYC field names: `is_foreseen`, `is_volatile`, `is_inert_active`, `is_unplayable`, `card_stack_count`
            let foreseen = iv
                .get("is_foreseen")
                .or_else(|| iv.get("foreseen"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let rebounded = iv.get("rebounded").and_then(|v| v.as_bool()).unwrap_or(false);
            let inert_active = iv.get("is_inert_active").and_then(|v| v.as_bool()).unwrap_or(false);
            let hand_selected = iv.get("hand_selected").and_then(|v| v.as_bool()).unwrap_or(false);
            let (purgeable, def_vol, def_expel, def_unplayable) = db
                .lookup_card(&code)
                .map(|(_, v)| (v.purgeable, v.volatile_card, v.expel, v.unplayable))
                .unwrap_or((true, false, false, false));
            let volatile_card = iv
                .get("is_volatile")
                .or_else(|| iv.get("volatile"))
                .and_then(|v| v.as_bool())
                .unwrap_or(def_vol || parsed.is_void_generated);
            let unplayable = iv
                .get("is_unplayable")
                .and_then(|v| v.as_bool())
                .unwrap_or(def_unplayable);
            let expel = iv.get("expel").and_then(|v| v.as_bool()).unwrap_or(def_expel);
            // Expand stacked duplicate cards in hand (`card_stack_count`)!
            let stack_count = iv
                .get("card_stack_count")
                .and_then(|v| v.as_i32())
                .unwrap_or(1)
                .clamp(1, 20) as usize;
            for _ in 0..stack_count {
                st.hand.push(LiveCard {
                    code: code.clone(),
                    id: parsed.id.clone(),
                    name: cname.clone(),
                    upgraded: parsed.upgraded,
                    void_stone: parsed.void_stone.clone(),
                    energy_override: energy_ov,
                    purgeable: purgeable && !volatile_card,
                    unplayable,
                    stored_value,
                    pet_ap_buff,
                    foreseen,
                    rebounded,
                    volatile_card,
                    expel,
                    inert_active,
                    hand_selected,
                    x: card_x,
                    y: card_y,
                    inst_id: *id,
                });
            }
        }
        st.hand.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));

        // 3. Live Enemies from obj_enemy instances
        for (ptr, name, id, x, y) in &insts {
            if name != "obj_enemy" {
                continue;
            }
            let iv = self.read_yyobj_vars(*ptr);
            let info_vars = match iv.get("info") {
                Some(GmVal::Struct(p)) => self.read_yyobj_vars(*p),
                _ => HashMap::new(),
            };
            let eg = |keys: &[&str], def: i32| -> i32 {
                for k in keys {
                    if let Some(v) = info_vars.get(*k).and_then(|x| x.as_i32()) {
                        return v;
                    }
                    if let Some(v) = iv.get(*k).and_then(|x| x.as_i32()) {
                        return v;
                    }
                }
                def
            };
            let es = |keys: &[&str], def: &str| -> String {
                for k in keys {
                    if let Some(s) = info_vars.get(*k).and_then(|x| x.as_str()) {
                        if !s.is_empty() { return s.to_string(); }
                    }
                    if let Some(s) = iv.get(*k).and_then(|x| x.as_str()) {
                        if !s.is_empty() { return s.to_string(); }
                    }
                }
                def.to_string()
            };
            // Verified YYC field names: `hp_current`, `ap_current`, `frenzy_current`, `fortitude`, `minion`, `infests`, `future_strike_array`
            let hp = eg(&["hp_current", "hp", "health"], 0);
            if hp <= 0 {
                continue;
            }
            let max_hp = eg(&["hp_max", "max_hp", "health_max"], hp);
            let enemy_id = es(&["id", "key", "enemy_id"], "");
            let ename = es(&["name"], "Enemy");
            let ap = eg(&["ap_current", "ap", "attack"], 3);
            let frenzy = eg(&["frenzy_current", "frenzy"], 1).max(1);
            let weak = eg(&["weak"], 0);
            let vuln = eg(&["vulnerable"], 0);
            let slow = eg(&["slow"], 0);
            let bleed = eg(&["bleed"], 0);
            let shii = eg(&["shii"], 0);
            let shock = eg(&["shock"], 0);
            let future_strike = match info_vars.get("future_strike_array").or_else(|| iv.get("future_strike_array")) {
                Some(GmVal::Array(fp)) => {
                    let mut total = 0i32;
                    for item in self.read_array(*fp, 64) {
                        if let Some(v) = item.as_i32() {
                            total += v;
                        } else if let GmVal::Struct(fs_p) = item {
                            let fsv = self.read_yyobj_vars(fs_p);
                            total += fsv
                                .get("amount")
                                .or_else(|| fsv.get("value"))
                                .or_else(|| fsv.get("damage"))
                                .and_then(|v| v.as_i32())
                                .unwrap_or(0);
                        }
                    }
                    total.max(eg(&["future_strike"], 0))
                }
                _ => eg(&["future_strike"], 0),
            };
            let block = eg(&["fortitude", "block"], 0);
            let fatigue = eg(&["fatigue"], 0);
            let congeal = eg(&["congeal"], 0);
            let amplify = eg(&["amplify"], 0);
            let tranquilize = eg(&["tranquilize"], 0);
            let evasive = eg(&["evasive"], 0);
            let taunt = eg(&["taunt"], 0);
            let immune = eg(&["immune"], 0) != 0;
            let minion = eg(&["minion"], 0) != 0;
            let passive = es(&["passive"], "").to_lowercase();
            let passive_val = eg(&["passive_value", "passive_val"], 0);
            let passive_counter = eg(&["hit_me_again", "in_time_i_grow", "passive_counter", "ability_counter"], 0);
            let blessed_shield_raw = eg(&["blessed_shield"], -1);
            let blessed_shield = if blessed_shield_raw >= 0 {
                blessed_shield_raw
            } else if passive == "blessed_plating" {
                1
            } else {
                0
            };
            let p_shift = eg(&["p_shift"], 0);
            let blood_retrieval_triggered = eg(&["blood_retrieval_triggered"], 0) != 0;
            let shackled_raw = eg(&["shackled"], -1);
            let shackled_ready = if shackled_raw >= 0 {
                shackled_raw > 0
            } else {
                passive == "shackled"
            };
            let ability_queued = es(&["ability_queued"], "").to_lowercase();

            // Read active Infest stacks on enemy (`info.infests` plural!)
            let mut infests = Vec::new();
            if let Some(GmVal::Array(ip)) = info_vars
                .get("infests")
                .or_else(|| info_vars.get("infest"))
                .or_else(|| iv.get("infests"))
                .or_else(|| iv.get("infest"))
            {
                for item in self.read_array(*ip, 16) {
                    if let GmVal::Struct(is) = item {
                        let isv = self.read_yyobj_vars(is);
                        let key = isv.get("key").or_else(|| isv.get("infest_key")).and_then(|v| v.as_str()).unwrap_or("infest").to_string();
                        let cd = isv.get("countdown").or_else(|| isv.get("count")).and_then(|v| v.as_i32()).unwrap_or(10);
                        let val = isv.get("value").and_then(|v| v.as_i32()).unwrap_or(cd);
                        let counter = isv.get("counter").and_then(|v| v.as_i32()).unwrap_or(0);
                        infests.push(LiveInfest { key, countdown: cd, value: val, counter });
                    }
                }
            }

            // Classify queued intent using full `enemy_abilities.json` table!
            let (intent_type, intent_dmg) = {
                let ab_def = db.enemy_abilities.get(&ability_queued);
                let atype = ab_def
                    .map(|d| d.ability_type.clone())
                    .unwrap_or_else(|| {
                        if ability_queued.is_empty() || ability_queued.contains("attack") || ability_queued.contains("strike") || ability_queued.contains("slash") {
                            "attack".to_string()
                        } else {
                            ability_queued.clone()
                        }
                    });
                let dmg = if atype == "attack" {
                    let eff_ap = if weak > 0 { ((ap as f64) * 0.75).ceil().max(1.0) as i32 } else { ap };
                    let eff_fr = (frenzy - slow).max(1);
                    (eff_ap * eff_fr).max(0)
                } else {
                    0
                };
                (atype, dmg)
            };

            let resolved_pval = if passive_val > 0 {
                passive_val
            } else {
                db.enemy_abilities
                    .get(&passive)
                    .map(|d| d.value_for_tier(st.floor.saturating_sub(1) as usize))
                    .unwrap_or(0)
            };

            st.enemies.push(LiveEnemy {
                inst_id: *id,
                enemy_id,
                name: ename,
                hp,
                max_hp,
                block,
                ap,
                frenzy,
                weak,
                vulnerable: vuln,
                slow,
                bleed,
                shii,
                shock,
                future_strike,
                fatigue,
                congeal,
                amplify,
                tranquilize,
                evasive,
                taunt,
                immune,
                minion,
                blessed_shield,
                p_shift,
                blood_retrieval_triggered,
                shackled_ready,
                passive,
                passive_val: resolved_pval,
                passive_counter,
                ability_queued,
                intent_type,
                intent_dmg,
                infests,
                x: *x,
                y: *y,
            });
        }
        st.enemies.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));

        // 4. Live Active Spell (`PLAYERRUN.active_spell` + `player.spell_cooldown` + `obj_button_spell` position)
        // plus End Turn button, Pet Action buttons, and DeckViewer / CardSelect tiles!
        let mut spell_btn_xy: Option<(f32, f32)> = None;
        let mut potion_btn_xy: Option<(f32, f32)> = None;
        for (ptr, name, _, x, y) in &insts {
            match name.as_str() {
                "obj_button_spell" => spell_btn_xy = Some((*x, *y)),
                "obj_button_potion" => potion_btn_xy = Some((*x, *y)),
                "obj_button_endturn" => {
                    let iv = self.read_yyobj_vars(*ptr);
                    st.end_turn_xy = Some([*x, *y]);
                    st.end_turn_disabled = iv.get("is_disabled").and_then(|v| v.as_bool()).unwrap_or(false);
                }
                "obj_button_pet_action" => {
                    let iv = self.read_yyobj_vars(*ptr);
                    let mut key = iv
                        .get("pet_action_name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    if key.is_empty() {
                        if let Some(GmVal::Struct(ap)) = iv.get("pet_action") {
                            let av = self.read_yyobj_vars(*ap);
                            if let Some(k) = av.get("key").and_then(|v| v.as_str()) {
                                key = k.to_string();
                            }
                        }
                    }
                    let is_disabled = iv.get("is_disabled").and_then(|v| v.as_bool()).unwrap_or(false);
                    let needs_target = iv.get("pet_action_target").and_then(|v| v.as_bool()).unwrap_or(false);
                    st.pet_action_buttons.push(LivePetActionBtn {
                        key,
                        is_disabled,
                        needs_target,
                        x: *x,
                        y: *y,
                    });
                }
                "obj_deckviewer" => {
                    let iv = self.read_yyobj_vars(*ptr);
                    if let Some(dt) = iv.get("deckviewerType").and_then(|v| v.as_str()) {
                        st.deckviewer_type = dt.to_lowercase();
                    }
                    st.deckviewer_y1 = iv.get("card_y1").and_then(|v| v.as_f64()).unwrap_or(140.0) as f32;
                    st.deckviewer_y2 = iv.get("card_y2").and_then(|v| v.as_f64()).unwrap_or((st.screen_h - 140.0) as f64) as f32;
                    st.deckviewer_card_count = iv.get("deckviewerCardCount").and_then(|v| v.as_i32()).unwrap_or(1);
                }
                "obj_card_tile" => {
                    let iv = self.read_yyobj_vars(*ptr);
                    let code = iv
                        .get("card_number")
                        .or_else(|| iv.get("number"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let is_interactable = iv.get("is_interactable").and_then(|v| v.as_bool()).unwrap_or(true);
                    if !code.is_empty() {
                        st.deckviewer_cards.push(LiveCardTile {
                            code,
                            is_interactable,
                            x: *x,
                            y: *y,
                        });
                    }
                }
                _ => {}
            }
        }
        st.pet_action_buttons.sort_by(|a, b| a.y.partial_cmp(&b.y).unwrap_or(std::cmp::Ordering::Equal));
        st.deckviewer_cards.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));

        // Resolve `button_end_pet_select` ("Proceed" button during `GameState_Pet_Select`) when visible!
        if let Some(btn_id) = battle_vars.get("button_end_pet_select").and_then(|v| v.as_i32()) {
            if let Some(&(bptr, bx, by)) = inst_by_id.get(&btn_id) {
                let bv = self.read_yyobj_vars(bptr);
                let vis = bv.get("is_visible").and_then(|v| v.as_bool()).unwrap_or(false);
                let dis = bv.get("is_disabled").and_then(|v| v.as_bool()).unwrap_or(false);
                if vis && !dis {
                    st.pet_select_end_xy = Some([bx, by]);
                }
            }
        }
        let active_spell = get_str(&["active_spell"], "");
        if !active_spell.is_empty() && active_spell != "none" && active_spell != "0" {
            let cd = get_stat(&["spell_cooldown"], 0);
            let val = get_stat(&["spell_value"], 0);
            let sname = db
                .spells
                .get(&active_spell)
                .map(|s| s.name.clone())
                .unwrap_or_else(|| active_spell.clone());
            let (sx, sy) = spell_btn_xy.unwrap_or((240.0, 780.0));
            st.spells.push(LiveSpell {
                id: active_spell,
                name: sname,
                cooldown: cd,
                value: val,
                ready: cd <= 0,
                x: sx,
                y: sy,
            });
        }

        // Belt Potion (`PLAYERRUN.potion_belt` + `obj_button_potion` presence/position)
        let belt_potion = get_str(&["potion_belt"], "");
        if !belt_potion.is_empty() && belt_potion != "none" && belt_potion != "0" {
            // Only mark ready if `obj_button_potion` still exists in the room (it disappears or disables after use)
            let btn_present = potion_btn_xy.is_some();
            let pname = db
                .potions
                .get(&belt_potion)
                .map(|p| p.name.clone())
                .unwrap_or_else(|| belt_potion.clone());
            let (px, py) = potion_btn_xy.unwrap_or((160.0, 260.0));
            if btn_present {
                st.potions.push(LivePotion {
                    id: belt_potion,
                    name: pname,
                    ready: true,
                    x: px,
                    y: py,
                });
            }
        }

        // Fallback scan for `obj_spell` / `obj_potion` instances if PLAYERRUN fields were absent
        if st.spells.is_empty() || st.potions.is_empty() {
            for (ptr, name, _, x, y) in &insts {
                if st.spells.is_empty() && (name == "obj_spell" || name == "obj_button_spell") {
                    let iv = self.read_yyobj_vars(*ptr);
                    if let Some(sid) = iv.get("spellNumber").or_else(|| iv.get("spell_id")).and_then(|v| v.as_str()) {
                        let cd = iv.get("spellCooldown").or_else(|| iv.get("spell_cooldown")).and_then(|v| v.as_i32()).unwrap_or(0);
                        let val = iv.get("spellValue").or_else(|| iv.get("spell_value")).and_then(|v| v.as_i32()).unwrap_or(0);
                        let active = iv.get("spellActive").and_then(|v| v.as_bool()).unwrap_or(cd == 0);
                        let sname = db.spells.get(sid).map(|s| s.name.clone()).unwrap_or_else(|| sid.to_string());
                        st.spells.push(LiveSpell {
                            id: sid.to_string(),
                            name: sname,
                            cooldown: cd,
                            value: val,
                            ready: cd <= 0 && active,
                            x: *x,
                            y: *y,
                        });
                    }
                } else if st.potions.is_empty() && (name == "obj_potion" || name == "obj_button_potion") {
                    let iv = self.read_yyobj_vars(*ptr);
                    if let Some(pid) = iv
                        .get("potion_number")
                        .or_else(|| iv.get("potion_id"))
                        .or_else(|| iv.get("potionNumber"))
                        .and_then(|v| v.as_str())
                    {
                        let pname = db.potions.get(pid).map(|p| p.name.clone()).unwrap_or_else(|| pid.to_string());
                        st.potions.push(LivePotion {
                            id: pid.to_string(),
                            name: pname,
                            ready: true,
                            x: *x,
                            y: *y,
                        });
                    }
                }
            }
        }

        // 5. On Pre-Fight / Deck Manager screens (`in_prefight`), populate `prefight_enemies` & `prefight_mob_name`
        // from live preview `obj_enemy` instances (rm_prefight) OR `ROOM.data.details.mob` -> `MOBGROUPS` (rm_deckmanager)!
        if has_prefight_obj {
            if !st.enemies.is_empty() {
                st.prefight_enemies = std::mem::take(&mut st.enemies);
            }
            let room_details = match room_data_vars.get("details") {
                Some(GmVal::Struct(dp)) => self.read_yyobj_vars(*dp),
                _ => HashMap::new(),
            };
            let mob_key_opt = room_details
                .get("mob")
                .and_then(|v| match v {
                    GmVal::Str(s) if !s.is_empty() => Some(s.clone()),
                    other => other.as_i32().map(|i| i.to_string()),
                });
            if let (Some(mob_key), Some(GmVal::DsMap(mg_map_id))) =
                (mob_key_opt, gvars.get("MOBGROUPS"))
            {
                let mg_map = self.read_ds_map(*mg_map_id, 512);
                if let Some(GmVal::Struct(mgs)) = mg_map.get(&mob_key) {
                    let mgv = self.read_yyobj_vars(*mgs);
                    if let Some(mname) = mgv.get("name").and_then(|v| v.as_str()) {
                        st.prefight_mob_name = mname.to_string();
                    }
                    if st.prefight_enemies.is_empty() {
                        if let Some(GmVal::Array(mp)) = mgv.get("monsters") {
                            let floor_scale = 1.0 + 0.12 * (st.floor.saturating_sub(1) as f64);
                            for (idx, mv) in self.read_array(*mp, 8).into_iter().enumerate() {
                                if let Some(eid) = mv.as_str() {
                                    if let Some(def) = db.enemies.get(eid) {
                                        let hp = ((def.base_hp as f64) * floor_scale).ceil() as i32;
                                        let pval = db
                                            .enemy_abilities
                                            .get(&def.passive)
                                            .map(|ab| ab.value_for_tier(st.floor.saturating_sub(1) as usize))
                                            .unwrap_or(0);
                                        st.prefight_enemies.push(LiveEnemy {
                                            inst_id: idx as i32,
                                            enemy_id: def.id.clone(),
                                            name: def.id.clone(),
                                            hp,
                                            max_hp: hp,
                                            ap: def.ap,
                                            frenzy: def.frenzy.max(1),
                                            minion: def.enemy_type == "minion",
                                            blessed_shield: if def.passive == "blessed_plating" { 1 } else { 0 },
                                            shackled_ready: def.passive == "shackled",
                                            passive: def.passive.clone(),
                                            passive_val: pval,
                                            intent_type: "attack".to_string(),
                                            intent_dmg: def.ap * def.frenzy.max(1),
                                            ..Default::default()
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if st.prefight_mob_name.is_empty() && !st.prefight_enemies.is_empty() {
                st.prefight_mob_name = st
                    .prefight_enemies
                    .iter()
                    .map(|e| e.name.as_str())
                    .collect::<Vec<_>>()
                    .join(" + ");
            }
            // In pre-fight / deck manager, make sure `belt_potion` is visible for simulation even without `obj_button_potion`
            if st.potions.is_empty() {
                let belt_potion = get_str(&["potion_belt"], "");
                if !belt_potion.is_empty() && belt_potion != "none" && belt_potion != "0" {
                    let pname = db
                        .potions
                        .get(&belt_potion)
                        .map(|p| p.name.clone())
                        .unwrap_or_else(|| belt_potion.clone());
                    st.potions.push(LivePotion {
                        id: belt_potion,
                        name: pname,
                        ready: true,
                        x: 160.0,
                        y: 260.0,
                    });
                }
            }

            // Read live Deck Manager & Pre-Fight UI instances (`obj_deckmanager_ini`, `obj_card_tile`,
            // `obj_card_base`, `obj_voidstone`, `obj_ui_deck`) for `F11` Apply Pre-Fight Suggestions!
            let in_dm = st.room_name == "rm_deckmanager";
            for (ptr, name, _, x, y) in &insts {
                if name == "obj_ui_deck" {
                    let iv = self.read_yyobj_vars(*ptr);
                    let vis = iv.get("is_visible").and_then(|v| v.as_bool()).unwrap_or(true);
                    let dis = iv.get("is_disabled").and_then(|v| v.as_bool()).unwrap_or(false);
                    if vis && !dis && *x > 1.0 && *y > 1.0 {
                        st.deck_button_xy = Some([*x, *y]);
                    }
                } else if in_dm && name == "obj_deckmanager_ini" {
                    let iv = self.read_yyobj_vars(*ptr);
                    st.dm_x1 = iv.get("x1").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                    st.dm_x2 = iv.get("x2").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                    st.dm_top = iv.get("top").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                    st.dm_bottom = iv.get("bottom").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                } else if in_dm && name == "obj_card_tile" {
                    let iv = self.read_yyobj_vars(*ptr);
                    let is_tooltip = iv.get("is_tooltip_card").and_then(|v| v.as_bool()).unwrap_or(false);
                    let cnt = iv.get("count").and_then(|v| v.as_i32()).unwrap_or(1);
                    if !is_tooltip && cnt > 0 {
                        if let Some(code) = iv.get("card_number").and_then(|v| v.as_str()) {
                            if !code.is_empty() {
                                let vis = iv.get("is_visible").and_then(|v| v.as_bool()).unwrap_or(true);
                                let inter = iv.get("is_interactable").and_then(|v| v.as_bool()).unwrap_or(true);
                                st.dm_deck_tiles.push(LiveCardTile {
                                    code: code.to_string(),
                                    is_interactable: vis && inter,
                                    x: *x,
                                    y: *y,
                                });
                            }
                        }
                    }
                } else if in_dm && name == "obj_card_base" {
                    let iv = self.read_yyobj_vars(*ptr);
                    let is_dm_card = iv.get("deck_manager_card").and_then(|v| v.as_bool()).unwrap_or(false);
                    let is_tooltip = iv.get("is_tooltip_card").and_then(|v| v.as_bool()).unwrap_or(false);
                    let cnt = iv.get("count").and_then(|v| v.as_i32()).unwrap_or(1);
                    if is_dm_card && !is_tooltip && cnt > 0 {
                        if let Some(code) = iv.get("card_number").and_then(|v| v.as_str()) {
                            if !code.is_empty() {
                                let vis = iv.get("is_visible").and_then(|v| v.as_bool()).unwrap_or(true);
                                let inter = iv.get("is_interactable").and_then(|v| v.as_bool()).unwrap_or(true);
                                st.dm_bp_cards.push(LiveCardTile {
                                    code: code.to_string(),
                                    is_interactable: vis && inter,
                                    x: *x,
                                    y: *y,
                                });
                            }
                        }
                    }
                } else if in_dm && name == "obj_voidstone" {
                    let iv = self.read_yyobj_vars(*ptr);
                    let cnt = iv.get("count").and_then(|v| v.as_i32()).unwrap_or(0);
                    let vis = iv.get("is_visible").and_then(|v| v.as_bool()).unwrap_or(true);
                    if vis && cnt > 0 {
                        let sid = iv.get("void_stone_number").and_then(|v| match v {
                            GmVal::Str(s) if !s.is_empty() => Some(s.clone()),
                            other => other.as_i32().map(|i| i.to_string()),
                        });
                        if let Some(stone_id) = sid {
                            st.dm_void_stones.push(LiveVoidStoneUi {
                                stone_id,
                                count: cnt,
                                x: *x,
                                y: *y,
                            });
                        }
                    }
                }
            }
            st.dm_deck_tiles.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));
            st.dm_bp_cards.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));
            st.dm_void_stones.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));
        }

        st
    }
}

fn find_module_base(handle: *mut c_void, target: &str) -> Option<usize> {
    let mut mods = [0usize; 256];
    let mut needed: u32 = 0;
    let ok = unsafe {
        EnumProcessModulesEx(
            handle,
            mods.as_mut_ptr(),
            (mods.len() * std::mem::size_of::<usize>()) as u32,
            &mut needed,
            LIST_MODULES_ALL,
        )
    };
    if ok == 0 {
        return None;
    }
    let count = (needed as usize) / std::mem::size_of::<usize>();
    let mut buf = [0u16; 260];
    for &m in &mods[..count.min(mods.len())] {
        let n = unsafe { GetModuleBaseNameW(handle, m, buf.as_mut_ptr(), buf.len() as u32) };
        if n > 0 {
            let name = String::from_utf16_lossy(&buf[..n as usize]);
            if name.eq_ignore_ascii_case(target) {
                return Some(m);
            }
        }
    }
    None
}

fn load_data_win_tables(path: &Path) -> Option<(Vec<String>, Vec<String>)> {
    let dw = fs::read(path).ok()?;
    let mut pos = 8usize;
    let mut chunks = HashMap::new();
    while pos + 8 <= dw.len() {
        let cname = String::from_utf8_lossy(&dw[pos..pos + 4]).into_owned();
        let csz = u32::from_le_bytes(dw[pos + 4..pos + 8].try_into().ok()?) as usize;
        chunks.insert(cname, pos + 8);
        pos += 8 + csz;
    }
    let read_list = |cname: &str| -> Vec<String> {
        let Some(&off) = chunks.get(cname) else {
            return Vec::new();
        };
        let cnt = u32::from_le_bytes(dw[off..off + 4].try_into().unwrap()) as usize;
        let mut out = Vec::with_capacity(cnt);
        for i in 0..cnt {
            let p = u32::from_le_bytes(dw[off + 4 + i * 4..off + 8 + i * 4].try_into().unwrap()) as usize;
            let sp = u32::from_le_bytes(dw[p..p + 4].try_into().unwrap()) as usize;
            let end = dw[sp..].iter().position(|&c| c == 0).map_or(sp, |k| sp + k);
            out.push(String::from_utf8_lossy(&dw[sp..end]).into_owned());
        }
        out
    };
    Some((read_list("ROOM"), read_list("OBJT")))
}
