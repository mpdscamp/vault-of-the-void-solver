//! Safe Win32 `SendInput` Battle Autoplayer for Vault of the Void.
//!
//! Features:
//! - Live speed multiplier (`0.25x` .. `5.0x`) controlled from the in-game overlay speed slider,
//!   hotkeys (`F6`/`F7`), or CLI (`--speed`).
//! - Instant ON/OFF toggle (`F8` or in-game overlay button) and emergency stop (`Esc` / `F9`).
//! - Binary-verified GameState gating (`gameState.type == 0`, `resolving == false`, empty queues)
//!   so inputs never fire mid-animation or during enemy turns.
//! - Multi-monitor DPI-accurate `SendInput` (`MOUSEEVENTF_VIRTUALDESK`) with smooth cubic drag
//!   curves for card play, purge (respecting `user_settings.purge_zone`), End Turn (respecting
//!   `user_settings.hold_end_turn`), spells, targeted belt potions, Weaver pet actions, and
//!   interactive Discard / CardSelect / PetSelect prompts.

use crate::engine::{card_choice_score, FightPlan, PlannedStep, StepKind};
use crate::gamedata::GameDb;
use crate::mem::{LiveBattleState, LiveCardTile, VotvReader};
use crate::overlay::Rect;
use crate::prefight::PrefightPlan;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

static LAST_SENDINPUT_BLOCKED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedSettings {
    speed: f32,
}

/// Path to `solver_settings.json` stored next to `votv_solver.exe`.
pub fn settings_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("solver_settings.json")))
        .unwrap_or_else(|| PathBuf::from("solver_settings.json"))
}

pub fn load_saved_speed_from(path: &Path) -> Option<f32> {
    let raw = fs::read_to_string(path).ok()?;
    let parsed: PersistedSettings = serde_json::from_str(&raw).ok()?;
    Some(clamp_speed(parsed.speed))
}

pub fn save_speed_to(path: &Path, speed: f32) {
    let rounded = (clamp_speed(speed) * 100.0).round() / 100.0;
    if let Ok(json) = serde_json::to_string_pretty(&PersistedSettings { speed: rounded }) {
        let _ = fs::write(path, json);
    }
}

pub fn load_saved_speed() -> Option<f32> {
    load_saved_speed_from(&settings_path())
}

pub fn save_speed_setting(speed: f32) {
    save_speed_to(&settings_path(), speed);
}

pub const MIN_SPEED: f32 = 0.25;
pub const MAX_SPEED: f32 = 5.0;

const INPUT_MOUSE: u32 = 0;
const MOUSEEVENTF_MOVE: u32 = 0x0001;
const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
const MOUSEEVENTF_WHEEL: u32 = 0x0800;
const MOUSEEVENTF_VIRTUALDESK: u32 = 0x4000;
const MOUSEEVENTF_ABSOLUTE: u32 = 0x8000;

const SM_XVIRTUALSCREEN: i32 = 76;
const SM_YVIRTUALSCREEN: i32 = 77;
const SM_CXVIRTUALSCREEN: i32 = 78;
const SM_CYVIRTUALSCREEN: i32 = 79;

const VK_LBUTTON: i32 = 0x01;
const VK_ESCAPE: i32 = 0x1B;
const VK_F6: i32 = 0x75;
const VK_F7: i32 = 0x76;
const VK_F8: i32 = 0x77;
const VK_F9: i32 = 0x78;
const VK_F10: i32 = 0x79;
const VK_F11: i32 = 0x7A;

#[repr(C)]
#[derive(Clone, Copy)]
struct MouseInput {
    dx: i32,
    dy: i32,
    mouse_data: u32,
    dw_flags: u32,
    time: u32,
    dw_extra_info: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
union InputUnion {
    mi: MouseInput,
    // Pad union to match Win32 `INPUT` size (40 bytes on x64, 28 bytes on x86)
    _pad: [usize; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct WinInput {
    r#type: u32,
    u: InputUnion,
}

#[link(name = "user32")]
extern "system" {
    fn SendInput(cInputs: u32, pInputs: *const WinInput, cbSize: i32) -> u32;
    fn GetSystemMetrics(nIndex: i32) -> i32;
    fn GetAsyncKeyState(vKey: i32) -> i16;
}

/// One concrete step queued by `F11` (Apply Pre-Fight Suggestions) in `rm_deckmanager`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrefightApplyOp {
    DeckToBackpack {
        code: String,
        name: String,
        expected_deck_count: usize,
    },
    BackpackToDeck {
        code: String,
        name: String,
        expected_deck_count: usize,
    },
    SocketStone {
        stone_id: String,
        stone_name: String,
        target_code: String,
        target_name: String,
        expected_stone_count: usize,
    },
}

/// Pure mouse decision for `F11` Pre-Fight auto-apply (unit-testable without Win32 SendInput).
#[derive(Debug, Clone, PartialEq)]
pub enum PrefightMouseAction {
    AlreadyDone,
    Skip(String),
    Wait,
    Click { gx: f32, gy: f32, label: String },
    Scroll { gx: f32, gy: f32, delta: i32, label: String },
    Drag { x0: f32, y0: f32, x1: f32, y1: f32, label: String },
}

/// Persistent autoplayer settings & live HUD telemetry.
#[derive(Debug, Clone)]
pub struct AutoplayState {
    pub enabled: bool,
    pub hud_visible: bool,
    pub speed: f32,
    pub status_text: String,
    pub last_action_at: Instant,
    pub last_acted_fp: u64,
    pub same_fp_retries: u8,
    // `F11` Pre-Fight Auto-Apply queue & retry tracking
    pub prefight_apply_pressed: bool,
    pub prefight_queue: VecDeque<PrefightApplyOp>,
    pub prefight_op_retries: u8,
    pub prefight_scrolls: u8,
    // Edge-trigger latch for global hotkeys
    prev_f6: bool,
    prev_f7: bool,
    prev_f8: bool,
    prev_f10: bool,
    prev_f11: bool,
    prev_stop: bool,
}

impl AutoplayState {
    pub fn new(enabled: bool, speed: f32) -> Self {
        let clamped = clamp_speed(speed);
        Self {
            enabled,
            hud_visible: true,
            speed: clamped,
            status_text: if enabled {
                format!("AUTO ON ({:.2}x)", clamped)
            } else {
                "AUTO OFF (F8)".to_string()
            },
            last_action_at: Instant::now() - Duration::from_secs(5),
            last_acted_fp: 0,
            same_fp_retries: 0,
            prefight_apply_pressed: false,
            prefight_queue: VecDeque::new(),
            prefight_op_retries: 0,
            prefight_scrolls: 0,
            prev_f6: false,
            prev_f7: false,
            prev_f8: false,
            prev_f10: false,
            prev_f11: false,
            prev_stop: false,
        }
    }

    pub fn is_applying_prefight(&self) -> bool {
        !self.prefight_queue.is_empty()
    }

    pub fn cancel_prefight_apply(&mut self, reason: Option<&str>) {
        if !self.prefight_queue.is_empty() {
            self.prefight_queue.clear();
            self.prefight_op_retries = 0;
            self.prefight_scrolls = 0;
            if let Some(r) = reason {
                self.status_text = r.to_string();
            }
        }
    }

    /// Snapshot all recommended Backpack ↔ Deck swaps and Void Stone sockets into a locked
    /// step-by-step execution queue (verified against live RAM after every action).
    pub fn enqueue_prefight_plan(&mut self, st: &LiveBattleState, pf: &PrefightPlan) -> usize {
        self.prefight_queue.clear();
        self.prefight_op_retries = 0;
        self.prefight_scrolls = 0;

        let mut deck_counts: HashMap<String, usize> = HashMap::new();
        for c in &st.deck {
            *deck_counts.entry(c.clone()).or_insert(0) += 1;
        }
        let mut stone_counts: HashMap<String, usize> = HashMap::new();
        for s in &st.loose_void_stones {
            *stone_counts.entry(s.clone()).or_insert(0) += 1;
        }

        for sw in &pf.swaps {
            if let Some(ref out_code) = sw.out_code {
                let cur = deck_counts.get(out_code).copied().unwrap_or(0);
                if cur > 0 {
                    let next = cur - 1;
                    deck_counts.insert(out_code.clone(), next);
                    self.prefight_queue.push_back(PrefightApplyOp::DeckToBackpack {
                        code: out_code.clone(),
                        name: sw.out_name.clone(),
                        expected_deck_count: next,
                    });
                }
            }
            let next_in = deck_counts.get(&sw.in_code).copied().unwrap_or(0) + 1;
            deck_counts.insert(sw.in_code.clone(), next_in);
            self.prefight_queue.push_back(PrefightApplyOp::BackpackToDeck {
                code: sw.in_code.clone(),
                name: sw.in_name.clone(),
                expected_deck_count: next_in,
            });
        }

        for sr in &pf.stone_recs {
            let cur = stone_counts.get(&sr.stone_id).copied().unwrap_or(0);
            if cur > 0 {
                let next = cur - 1;
                stone_counts.insert(sr.stone_id.clone(), next);
                self.prefight_queue.push_back(PrefightApplyOp::SocketStone {
                    stone_id: sr.stone_id.clone(),
                    stone_name: sr.stone_name.clone(),
                    target_code: sr.target_code.clone(),
                    target_name: sr.target_name.clone(),
                    expected_stone_count: next,
                });
            }
        }

        let n = self.prefight_queue.len();
        if n > 0 {
            self.status_text = format!("APPLYING PRE-FIGHT (0/{n})");
        }
        n
    }

    pub fn set_enabled(&mut self, on: bool, reason: Option<&str>) {
        self.enabled = on;
        self.same_fp_retries = 0;
        self.last_acted_fp = 0;
        self.status_text = match (on, reason) {
            (true, _) => format!("AUTO ON ({:.2}x)", self.speed),
            (false, Some(r)) => format!("PAUSED: {r}"),
            (false, None) => "AUTO OFF (F8)".to_string(),
        };
    }

    pub fn set_speed(&mut self, s: f32) {
        self.speed = clamp_speed(s);
        if self.enabled {
            self.status_text = format!("AUTO ON ({:.2}x)", self.speed);
        }
    }

    /// Poll global keyboard hotkeys (`F8` toggle, `F6`/`F7` speed -/+, `F10` HUD show/hide,
    /// `F11` apply Pre-Fight suggestions, `Esc`/`F9` emergency stop).
    /// Returns `true` if any state changed (so overlay/main loop should react immediately).
    pub fn poll_hotkeys(&mut self) -> bool {
        let down = |vk: i32| unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 };
        let f6 = down(VK_F6);
        let f7 = down(VK_F7);
        let f8 = down(VK_F8);
        let f10 = down(VK_F10);
        let f11 = down(VK_F11);
        let stop = down(VK_ESCAPE) || down(VK_F9);
        let mut changed = false;

        if stop && !self.prev_stop && (self.enabled || self.is_applying_prefight()) {
            self.cancel_prefight_apply(None);
            self.set_enabled(false, Some("STOPPED (Esc/F9)"));
            release_all_mouse_buttons();
            changed = true;
        } else if f8 && !self.prev_f8 {
            let next = !self.enabled;
            self.set_enabled(next, None);
            if !next {
                release_all_mouse_buttons();
            }
            changed = true;
        }
        if f6 && !self.prev_f6 {
            let step = if self.speed > 2.0 { 0.5 } else { 0.25 };
            self.set_speed(self.speed - step);
            changed = true;
        }
        if f7 && !self.prev_f7 {
            let step = if self.speed >= 2.0 { 0.5 } else { 0.25 };
            self.set_speed(self.speed + step);
            changed = true;
        }
        if f10 && !self.prev_f10 {
            self.hud_visible = !self.hud_visible;
            changed = true;
        }
        if f11 && !self.prev_f11 {
            self.prefight_apply_pressed = true;
            changed = true;
        }

        self.prev_f6 = f6;
        self.prev_f7 = f7;
        self.prev_f8 = f8;
        self.prev_f10 = f10;
        self.prev_f11 = f11;
        self.prev_stop = stop;
        changed
    }

    pub fn is_cooldown_elapsed(&self) -> bool {
        self.last_action_at.elapsed() >= Duration::from_millis(step_delay_ms(self.speed))
    }
}

#[inline]
pub fn clamp_speed(speed: f32) -> f32 {
    if !speed.is_finite() {
        1.0
    } else {
        speed.clamp(MIN_SPEED, MAX_SPEED)
    }
}

/// Delay between consecutive battle actions as a function of speed slider (`0.25x`..`5.0x`).
pub fn step_delay_ms(speed: f32) -> u64 {
    let s = clamp_speed(speed);
    (450.0 / s).round().clamp(55.0, 1800.0) as u64
}

/// Smooth card drag travel duration in milliseconds.
pub fn drag_duration_ms(speed: f32) -> u64 {
    let s = clamp_speed(speed);
    (200.0 / s).round().clamp(45.0, 750.0) as u64
}

/// Number of interpolated cursor points during a drag gesture.
pub fn drag_steps(speed: f32) -> usize {
    let s = clamp_speed(speed);
    (14.0 / s.sqrt()).round().clamp(5.0, 24.0) as usize
}

/// Hover dwell after moving cursor onto a card/button so GameMaker's `Step_0` sets `hover = true`
/// before `LEFTDOWN` fires (at least 38ms = 2+ frames at 60 FPS).
pub fn hover_dwell_ms(speed: f32) -> u64 {
    let s = clamp_speed(speed);
    (60.0 / s.sqrt()).round().clamp(38.0, 100.0) as u64
}

/// LMB hold duration for a standard click.
pub fn click_hold_ms(speed: f32) -> u64 {
    let s = clamp_speed(speed);
    (48.0 / s.sqrt()).round().clamp(28.0, 90.0) as u64
}

/// Pause at the drop target before releasing LMB so GameMaker's card physics & target lock catch up.
pub fn drop_settle_ms(speed: f32) -> u64 {
    let s = clamp_speed(speed);
    (90.0 / s.sqrt()).round().clamp(45.0, 160.0) as u64
}

/// Map a normalized slider value `t` in `[0.0, 1.0]` to speed in `[0.25, 5.0]` (logarithmic feel so
/// `0.5` sits near `1.0x`–`1.25x` and slow/fast ends both have fine control!).
pub fn slider_t_to_speed(t: f32) -> f32 {
    let tc = t.clamp(0.0, 1.0);
    // Exponential curve: MIN_SPEED * (MAX_SPEED / MIN_SPEED)^t
    let raw = MIN_SPEED * (MAX_SPEED / MIN_SPEED).powf(tc);
    // Snap cleanly to 0.05 increments
    ((raw * 20.0).round() / 20.0).clamp(MIN_SPEED, MAX_SPEED)
}

/// Inverse of `slider_t_to_speed`: maps speed in `[0.25, 5.0]` to slider position `t` in `[0.0, 1.0]`.
pub fn speed_to_slider_t(speed: f32) -> f32 {
    let s = clamp_speed(speed);
    ((s / MIN_SPEED).ln() / (MAX_SPEED / MIN_SPEED).ln()).clamp(0.0, 1.0)
}

/// Map GameMaker GUI coordinates `(gx, gy)` to physical desktop pixels within `client_rect`.
pub fn gui_to_screen(gx: f32, gy: f32, screen_w: f32, screen_h: f32, rect: Rect) -> (i32, i32) {
    let rw = (rect.right - rect.left).max(1) as f32;
    let rh = (rect.bottom - rect.top).max(1) as f32;
    let sw = screen_w.max(1.0);
    let sh = screen_h.max(1.0);
    let sx = rect.left + ((gx / sw) * rw).round() as i32;
    let sy = rect.top + ((gy / sh) * rh).round() as i32;
    (sx.clamp(rect.left + 2, rect.right - 2), sy.clamp(rect.top + 2, rect.bottom - 2))
}

fn emergency_abort_pressed() -> bool {
    unsafe { ((GetAsyncKeyState(VK_ESCAPE) as u16 | GetAsyncKeyState(VK_F9) as u16) & 0x8000) != 0 }
}

fn send_mouse_ex(dx: i32, dy: i32, mouse_data: u32, flags: u32) {
    let inp = WinInput {
        r#type: INPUT_MOUSE,
        u: InputUnion {
            mi: MouseInput {
                dx,
                dy,
                mouse_data,
                dw_flags: flags,
                time: 0,
                dw_extra_info: 0,
            },
        },
    };
    let sent = unsafe { SendInput(1, &inp, size_of::<WinInput>() as i32) };
    if sent == 0 {
        LAST_SENDINPUT_BLOCKED.store(true, Ordering::Relaxed);
    }
}

fn send_mouse(dx: i32, dy: i32, flags: u32) {
    send_mouse_ex(dx, dy, 0, flags);
}

fn scroll_wheel_at(x: i32, y: i32, delta: i32) -> bool {
    if emergency_abort_pressed() {
        return false;
    }
    move_mouse_abs(x, y);
    if !interruptible_sleep(18) {
        return false;
    }
    send_mouse_ex(0, 0, delta as u32, MOUSEEVENTF_WHEEL);
    interruptible_sleep(35)
}

fn release_all_mouse_buttons() {
    send_mouse(0, 0, MOUSEEVENTF_LEFTUP);
    send_mouse(0, 0, MOUSEEVENTF_RIGHTUP);
}

fn move_mouse_abs(screen_x: i32, screen_y: i32) {
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);
        let nx = (((screen_x - vx) as f64) * 65535.0 / ((vw - 1).max(1) as f64)).round() as i32;
        let ny = (((screen_y - vy) as f64) * 65535.0 / ((vh - 1).max(1) as f64)).round() as i32;
        send_mouse(
            nx.clamp(0, 65535),
            ny.clamp(0, 65535),
            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
        );
    }
}

/// Sleep in short slices so Esc/F9 abort is near-instantaneous even at 0.25x speed.
fn interruptible_sleep(ms: u64) -> bool {
    let deadline = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < deadline {
        if emergency_abort_pressed() {
            release_all_mouse_buttons();
            return false;
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        thread::sleep(rem.min(Duration::from_millis(12)));
    }
    true
}

fn click_at(x: i32, y: i32, hold_ms: u64) -> bool {
    move_mouse_abs(x, y);
    if !interruptible_sleep(42) {
        return false;
    }
    send_mouse(0, 0, MOUSEEVENTF_LEFTDOWN);
    let ok = interruptible_sleep(hold_ms);
    send_mouse(0, 0, MOUSEEVENTF_LEFTUP);
    ok
}

fn right_click_cancel() -> bool {
    send_mouse(0, 0, MOUSEEVENTF_RIGHTDOWN);
    let ok = interruptible_sleep(35);
    send_mouse(0, 0, MOUSEEVENTF_RIGHTUP);
    ok
}

fn right_hold_at(x: i32, y: i32, hold_ms: u64) -> bool {
    move_mouse_abs(x, y);
    if !interruptible_sleep(45) {
        return false;
    }
    send_mouse(0, 0, MOUSEEVENTF_RIGHTDOWN);
    let ok = interruptible_sleep(hold_ms);
    send_mouse(0, 0, MOUSEEVENTF_RIGHTUP);
    ok
}

fn drag_smooth(x0: i32, y0: i32, x1: i32, y1: i32, speed: f32) -> bool {
    let dwell = hover_dwell_ms(speed);
    let hold = click_hold_ms(speed);
    let dur = drag_duration_ms(speed);
    let steps = drag_steps(speed);
    let settle = drop_settle_ms(speed);

    move_mouse_abs(x0, y0);
    if !interruptible_sleep(dwell) {
        return false;
    }
    send_mouse(0, 0, MOUSEEVENTF_LEFTDOWN);
    if !interruptible_sleep(hold) {
        send_mouse(0, 0, MOUSEEVENTF_LEFTUP);
        return false;
    }

    let step_ms = (dur / (steps as u64).max(1)).max(5);
    for i in 1..=steps {
        let u = (i as f32) / (steps as f32);
        // Smooth cubic ease-out so the card arrives cleanly and locks onto targets
        let t = 1.0 - (1.0 - u).powi(3);
        let cx = (x0 as f32 + (x1 - x0) as f32 * t).round() as i32;
        let cy = (y0 as f32 + (y1 - y0) as f32 * t).round() as i32;
        move_mouse_abs(cx, cy);
        if !interruptible_sleep(step_ms) {
            send_mouse(0, 0, MOUSEEVENTF_LEFTUP);
            return false;
        }
    }

    let ok = interruptible_sleep(settle);
    send_mouse(0, 0, MOUSEEVENTF_LEFTUP);
    ok
}

/// Native Click-To-Play gesture when `PLAYERDATA.user_settings.click_to_play == true`.
/// In Vault of the Void, `grab_card_start` initializes `click_to_play_timer = 0.5s` (`500 ms`);
/// releasing LMB within 0.5s keeps the card grabbed (`click_to_play_timer = 0`), and a second click
/// at `(x1, y1)` immediately invokes `grab_card_release()` at any speed (`0.25x`..`5.0x`)!
fn click_to_play_card(x0: i32, y0: i32, x1: i32, y1: i32, speed: f32) -> bool {
    let dwell = hover_dwell_ms(speed);
    let hold = click_hold_ms(speed);
    let dur = (drag_duration_ms(speed) * 3 / 4).max(40);
    let steps = (drag_steps(speed) / 2).max(4);
    let settle = drop_settle_ms(speed);

    // 1. Hover & click card to pick it up (`grabbing = true`, `click_to_play_timer = 0` on release)
    move_mouse_abs(x0, y0);
    if !interruptible_sleep(dwell) {
        return false;
    }
    send_mouse(0, 0, MOUSEEVENTF_LEFTDOWN);
    if !interruptible_sleep(hold) {
        send_mouse(0, 0, MOUSEEVENTF_LEFTUP);
        return false;
    }
    send_mouse(0, 0, MOUSEEVENTF_LEFTUP);
    if !interruptible_sleep(32) {
        return false;
    }

    // 2. Glide smoothly to target so `grab_check_target_enemy` updates target lock cleanly
    let step_ms = (dur / (steps as u64).max(1)).max(5);
    for i in 1..=steps {
        let u = (i as f32) / (steps as f32);
        let t = 1.0 - (1.0 - u).powi(3);
        let cx = (x0 as f32 + (x1 - x0) as f32 * t).round() as i32;
        let cy = (y0 as f32 + (y1 - y0) as f32 * t).round() as i32;
        move_mouse_abs(cx, cy);
        if !interruptible_sleep(step_ms) {
            return false;
        }
    }

    // 3. Settle on target, then click to play (`grab_card_release()`)
    if !interruptible_sleep(settle) {
        return false;
    }
    send_mouse(0, 0, MOUSEEVENTF_LEFTDOWN);
    let ok = interruptible_sleep(hold);
    send_mouse(0, 0, MOUSEEVENTF_LEFTUP);
    ok
}

/// Compute safe drop GUI coordinates for playing a card:
/// - Ensures `y <= 0.72 * screen_h` (strictly above `0.75 * H` cancel line)
/// - Ensures `x <= 0.785 * screen_w` when `purge_zone` is enabled (strictly outside `in_purge_zone` `[0.80*W, W]`)
///   so targeting a rightmost enemy never accidentally purges the card!
pub fn compute_play_drop_gui(
    st: &LiveBattleState,
    target_enemy: Option<usize>,
    fallback_dst: Option<[f32; 2]>,
) -> [f32; 2] {
    let sw = st.screen_w.max(1280.0);
    let sh = st.screen_h.max(720.0);
    let [mut gx, mut gy] = target_enemy
        .and_then(|ei| st.enemies.get(ei).map(|e| [e.x, e.y]))
        .or(fallback_dst)
        .unwrap_or([sw * 0.48, sh * 0.45]);
    if st.setting_purge_zone {
        gx = gx.min(sw * 0.785);
    }
    gy = gy.clamp(sh * 0.12, sh * 0.72);
    [gx.clamp(32.0, sw - 32.0), gy]
}

/// Pure decision for interactive mid-battle prompts (unit-testable without sending OS input).
#[derive(Debug, Clone, PartialEq)]
pub enum PromptAction {
    Click { gx: f32, gy: f32, status: String },
    Scroll { gx: f32, gy: f32, delta: i32, status: String },
}

/// Decide the next action for interactive mid-battle prompts:
/// - `12 = GameState_CardDiscard`: click lowest-value unselected card in hand (`!hand_selected`)
/// - `17 = GameState_CardSelect`: scroll off-screen `obj_card_tile` into `[card_y1, card_y2]` or click it
/// - `22 = GameState_Pet_Weave`: click lowest-AP board pet to replace when all 3 slots are full
/// - `23 = GameState_Pet_Select`: click highest-AP board pet, or click `button_end_pet_select` ("Proceed")
pub fn decide_interactive_prompt(
    st: &LiveBattleState,
    same_fp_as_last: bool,
    db: &GameDb,
) -> Option<PromptAction> {
    if !st.in_battle || st.game_state_resolving {
        return None;
    }
    match st.game_state_type {
        12 if !st.hand.is_empty() => {
            let unselected: Vec<usize> = (0..st.hand.len())
                .filter(|&i| !st.hand[i].hand_selected)
                .collect();
            let worst = *unselected.iter().min_by(|&&a, &&b| {
                card_choice_score(&st.hand[a].code, db)
                    .partial_cmp(&card_choice_score(&st.hand[b].code, db))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })?;
            let c = &st.hand[worst];
            Some(PromptAction::Click {
                gx: c.x,
                gy: c.y,
                status: format!("AUTO: Discard {}", c.name),
            })
        }
        17 if !st.deckviewer_cards.is_empty() => {
            let interactable: Vec<usize> = st
                .deckviewer_cards
                .iter()
                .enumerate()
                .filter(|(_, t)| t.is_interactable)
                .map(|(i, _)| i)
                .collect();
            if interactable.is_empty() {
                return None;
            }
            let pick_worst = st.deckviewer_type.contains("discard")
                || st.deckviewer_type.contains("expel")
                || st.deckviewer_type.contains("sift");
            let chosen = if pick_worst {
                *interactable.iter().min_by(|&&a, &&b| {
                    card_choice_score(&st.deckviewer_cards[a].code, db)
                        .partial_cmp(&card_choice_score(&st.deckviewer_cards[b].code, db))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })?
            } else {
                *interactable.iter().max_by(|&&a, &&b| {
                    card_choice_score(&st.deckviewer_cards[a].code, db)
                        .partial_cmp(&card_choice_score(&st.deckviewer_cards[b].code, db))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })?
            };
            let tile = &st.deckviewer_cards[chosen];
            let has_bounds = st.deckviewer_y2 > st.deckviewer_y1 + 60.0;
            if has_bounds && (tile.y > st.deckviewer_y2 - 24.0 || tile.y < st.deckviewer_y1 + 24.0) {
                let delta = if tile.y > st.deckviewer_y2 - 24.0 { -240 } else { 240 };
                return Some(PromptAction::Scroll {
                    gx: st.screen_w * 0.5,
                    gy: (st.deckviewer_y1 + st.deckviewer_y2) * 0.5,
                    delta,
                    status: format!("AUTO: Scroll to {}", db.card_name(&tile.code)),
                });
            }
            Some(PromptAction::Click {
                gx: tile.x,
                gy: tile.y,
                status: format!("AUTO: Select {}", db.card_name(&tile.code)),
            })
        }
        22 if !st.pets.is_empty() => {
            let lowest = (0..st.pets.len()).min_by_key(|&i| st.pets[i].ap)?;
            let p = &st.pets[lowest];
            Some(PromptAction::Click {
                gx: p.x,
                gy: p.y,
                status: format!("AUTO: Replace Pet {}", p.name),
            })
        }
        23 => {
            let need_proceed = st.pets.is_empty()
                || (st.pet_select_end_xy.is_some() && same_fp_as_last);
            if need_proceed {
                let [bx, by] = st.pet_select_end_xy?;
                return Some(PromptAction::Click {
                    gx: bx,
                    gy: by,
                    status: "AUTO: Proceed Pet Select".to_string(),
                });
            }
            let best = (0..st.pets.len()).max_by_key(|&i| st.pets[i].ap)?;
            let p = &st.pets[best];
            Some(PromptAction::Click {
                gx: p.x,
                gy: p.y,
                status: format!("AUTO: Select Pet {}", p.name),
            })
        }
        _ => None,
    }
}

/// Handle interactive battle prompts (`12=CardDiscard`, `17=CardSelect`, `22=Pet_Weave`, `23=Pet_Select`)
/// so the Autoplayer never stalls on Discard, Sift, Vision, Recur, CardSelect, PetWeave, or PetSelect cards.
pub fn handle_interactive_prompt(
    st: &LiveBattleState,
    fp: u64,
    rect: Rect,
    ap: &mut AutoplayState,
    db: &GameDb,
) -> bool {
    if !ap.enabled || !st.in_battle || !ap.is_cooldown_elapsed() {
        return false;
    }
    let Some(action) = decide_interactive_prompt(st, fp == ap.last_acted_fp, db) else {
        return false;
    };
    let hold = click_hold_ms(ap.speed);
    let ok = match action {
        PromptAction::Click { gx, gy, status } => {
            let (sx, sy) = gui_to_screen(gx, gy, st.screen_w, st.screen_h, rect);
            ap.status_text = status;
            ap.last_acted_fp = fp;
            click_at(sx, sy, hold)
        }
        PromptAction::Scroll { gx, gy, delta, status } => {
            let (sx, sy) = gui_to_screen(gx, gy, st.screen_w, st.screen_h, rect);
            ap.status_text = status;
            scroll_wheel_at(sx, sy, delta)
        }
    };
    ap.last_action_at = Instant::now();
    if !ok {
        ap.set_enabled(false, Some("STOPPED (Esc/F9)"));
    }
    true
}

/// Execute Step #1 of the current `FightPlan` when Vault of the Void is idle in `PlayerBattle`!
/// Always executes only Step #1, then re-reads RAM and re-solves (adapts instantly to card draws,
/// random triggers, procs, and interactive prompts!).
pub fn execute_next_step(
    reader: &mut VotvReader,
    st: &LiveBattleState,
    fp: u64,
    plan: &FightPlan,
    rect: Rect,
    ap: &mut AutoplayState,
    db: &GameDb,
) -> bool {
    if !ap.enabled || !ap.is_cooldown_elapsed() {
        return false;
    }

    // Never fight the user while Left Mouse Button is physically held (e.g. clicking AUTO ON or dragging Speed Slider)
    if unsafe { (GetAsyncKeyState(VK_LBUTTON) as u16 & 0x8000) != 0 } {
        return false;
    }

    // First handle any active interactive prompt (`12=CardDiscard`, `17=CardSelect`, `22=Pet_Weave`, `23=Pet_Select`)
    if handle_interactive_prompt(st, fp, rect, ap, db) {
        return true;
    }

    // Strictly gate normal battle actions on GameState_PlayerBattle idle state!
    if !st.is_ready_for_player_action() {
        return false;
    }

    // If a card is somehow stuck grabbed on the cursor (e.g. user clicked a card or previous gesture interrupted),
    // send a clean Right-Click (`grab_card_cancel`) first so it returns to hand cleanly!
    if st.has_card_grabbing {
        LAST_SENDINPUT_BLOCKED.store(false, Ordering::Relaxed);
        ap.status_text = "AUTO: Cancel stuck grab".to_string();
        let ok = right_click_cancel();
        ap.last_action_at = Instant::now();
        if LAST_SENDINPUT_BLOCKED.load(Ordering::Relaxed) {
            ap.set_enabled(false, Some("Run as Admin (UIPI blocked)"));
            return false;
        }
        if !ok {
            ap.set_enabled(false, Some("STOPPED (Esc/F9)"));
        }
        return true;
    }

    let Some(step) = plan.steps.first() else {
        return false;
    };

    // Retry guard against stuck state (auto-pause after 3 failed attempts on identical RAM state)
    if fp == ap.last_acted_fp {
        ap.same_fp_retries = ap.same_fp_retries.saturating_add(1);
        if ap.same_fp_retries > 3 {
            ap.set_enabled(false, Some("Action did not apply"));
            return false;
        }
    } else {
        ap.last_acted_fp = fp;
        ap.same_fp_retries = 0;
    }

    LAST_SENDINPUT_BLOCKED.store(false, Ordering::Relaxed);
    let ok = perform_step(reader, st, step, rect, ap, db);
    ap.last_action_at = Instant::now();
    if LAST_SENDINPUT_BLOCKED.load(Ordering::Relaxed) {
        ap.set_enabled(false, Some("Run as Admin (UIPI blocked)"));
        return false;
    }
    if !ok {
        ap.set_enabled(false, Some("STOPPED (Esc/F9)"));
    }
    true
}

fn perform_step(
    reader: &mut VotvReader,
    st: &LiveBattleState,
    step: &PlannedStep,
    rect: Rect,
    ap: &mut AutoplayState,
    db: &GameDb,
) -> bool {
    let speed = ap.speed;
    let hold = click_hold_ms(speed);
    let settle = drop_settle_ms(speed);

    match &step.kind {
        StepKind::PlayCard { hand_idx, card_name, target_enemy } => {
            let src_gui = st
                .hand
                .get(*hand_idx)
                .map(|c| [c.x, c.y])
                .or(step.src_xy);
            let Some([gx0, gy0]) = src_gui else { return true };
            // Safe drop target: strictly above `0.75*H` and outside `in_purge_zone` (`[0.80*W, W]`)!
            let [gx1, gy1] = compute_play_drop_gui(st, *target_enemy, step.dst_xy);
            let (x0, y0) = gui_to_screen(gx0, gy0, st.screen_w, st.screen_h, rect);
            let (x1, y1) = gui_to_screen(gx1, gy1, st.screen_w, st.screen_h, rect);
            ap.status_text = format!("AUTO: Play {card_name}");
            if st.setting_click_to_play {
                click_to_play_card(x0, y0, x1, y1, speed)
            } else {
                drag_smooth(x0, y0, x1, y1, speed)
            }
        }

        StepKind::PurgeCard { hand_idx, card_name } => {
            let src_gui = st
                .hand
                .get(*hand_idx)
                .map(|c| [c.x, c.y])
                .or(step.src_xy);
            let Some([gx0, gy0]) = src_gui else { return true };
            let (x0, y0) = gui_to_screen(gx0, gy0, st.screen_w, st.screen_h, rect);
            ap.status_text = format!("AUTO: Purge {card_name}");
            if st.setting_purge_zone {
                // Binary-verified `in_purge_zone`: x in [0.8*W, W], y in [0, 0.75*H]
                let (x1, y1) = gui_to_screen(st.screen_w * 0.90, st.screen_h * 0.45, st.screen_w, st.screen_h, rect);
                if st.setting_click_to_play {
                    click_to_play_card(x0, y0, x1, y1, speed)
                } else {
                    drag_smooth(x0, y0, x1, y1, speed)
                }
            } else {
                // Purge Zone disabled in settings: hold Right-Click on the card until it purges!
                right_hold_at(x0, y0, 560)
            }
        }

        StepKind::CastSpell { spell_idx, spell_name, target_enemy } => {
            let src_gui = st
                .spells
                .get(*spell_idx)
                .map(|s| [s.x, s.y])
                .or(step.src_xy);
            let Some([gx, gy]) = src_gui else { return true };
            let (sx, sy) = gui_to_screen(gx, gy, st.screen_w, st.screen_h, rect);
            ap.status_text = format!("AUTO: Spell {spell_name}");
            if !click_at(sx, sy, hold) {
                return false;
            }
            if let Some(ei) = target_enemy {
                let dst_gui = st.enemies.get(*ei).map(|e| [e.x, e.y]).or(step.dst_xy);
                if let Some([tx, ty]) = dst_gui {
                    if !interruptible_sleep(settle) {
                        return false;
                    }
                    let (ex, ey) = gui_to_screen(tx, ty, st.screen_w, st.screen_h, rect);
                    return click_at(ex, ey, hold);
                }
            }
            true
        }

        StepKind::UsePotion { potion_idx, potion_name, target_enemy } => {
            let src_gui = st
                .potions
                .get(*potion_idx)
                .map(|p| [p.x, p.y])
                .or(step.src_xy);
            let Some([gx, gy]) = src_gui else { return true };
            let (sx, sy) = gui_to_screen(gx, gy, st.screen_w, st.screen_h, rect);
            ap.status_text = format!("AUTO: Potion {potion_name}");
            if !click_at(sx, sy, hold) {
                return false;
            }
            if let Some(ei) = target_enemy {
                let dst_gui = st.enemies.get(*ei).map(|e| [e.x, e.y]).or(step.dst_xy);
                if let Some([tx, ty]) = dst_gui {
                    if !interruptible_sleep(settle) {
                        return false;
                    }
                    let (ex, ey) = gui_to_screen(tx, ty, st.screen_w, st.screen_h, rect);
                    return click_at(ex, ey, hold);
                }
            }
            true
        }

        StepKind::PetAction { pet_slot, pet_name, action_key, target_enemy } => {
            let pet_gui = st
                .pets
                .iter()
                .find(|p| p.slot == *pet_slot)
                .map(|p| [p.x, p.y])
                .or(step.src_xy);
            let Some([px, py]) = pet_gui else { return true };
            let (sx, sy) = gui_to_screen(px, py, st.screen_w, st.screen_h, rect);
            ap.status_text = format!("AUTO: Pet {pet_name} ({action_key})");
            // 1. Focus the board pet to reveal `obj_button_pet_action` buttons
            if !click_at(sx, sy, hold) {
                return false;
            }
            // 2. Poll live RAM briefly for `obj_button_pet_action` instances
            let poll_until = Instant::now() + Duration::from_millis(380);
            let mut found_btn = None;
            while Instant::now() < poll_until {
                if !interruptible_sleep(35) {
                    return false;
                }
                let fresh = reader.snapshot(db);
                if !fresh.pet_action_buttons.is_empty() {
                    let want_low = action_key.to_lowercase();
                    found_btn = fresh
                        .pet_action_buttons
                        .iter()
                        .find(|b| !b.is_disabled && b.key.to_lowercase().contains(&want_low))
                        .or_else(|| fresh.pet_action_buttons.iter().find(|b| !b.is_disabled))
                        .cloned();
                    if found_btn.is_some() {
                        break;
                    }
                }
            }
            let Some(btn) = found_btn else {
                return true;
            };
            let (bx, by) = gui_to_screen(btn.x, btn.y, st.screen_w, st.screen_h, rect);
            if !click_at(bx, by, hold) {
                return false;
            }
            // 3. Click target enemy if this pet action targets an enemy
            if let Some(ei) = target_enemy {
                let dst_gui = st.enemies.get(*ei).map(|e| [e.x, e.y]).or(step.dst_xy);
                if let Some([tx, ty]) = dst_gui {
                    if !interruptible_sleep(settle) {
                        return false;
                    }
                    let (ex, ey) = gui_to_screen(tx, ty, st.screen_w, st.screen_h, rect);
                    return click_at(ex, ey, hold);
                }
            }
            true
        }

        StepKind::EndTurn => {
            if st.end_turn_disabled {
                return true;
            }
            let [gx, gy] = st
                .end_turn_xy
                .unwrap_or([st.screen_w * 0.90, st.screen_h * 0.86]);
            let (ex, ey) = gui_to_screen(gx, gy, st.screen_w, st.screen_h, rect);
            ap.status_text = "AUTO: End Turn".to_string();
            // Respect Vault of the Void's `user_settings.hold_end_turn` (`hold_timer >= 0.6s`)!
            let dur = if st.setting_hold_end_turn { 680 } else { hold };
            click_at(ex, ey, dur)
        }
    }
}

fn count_code(list: &[String], code: &str) -> usize {
    list.iter().filter(|c| c.as_str() == code).count()
}

fn pick_best_tile<'a>(
    tiles: &'a [LiveCardTile],
    code: &str,
    top: f32,
    bot: f32,
    pad: f32,
) -> Option<&'a LiveCardTile> {
    let mid = (top + bot) * 0.5;
    let in_view = |t: &LiveCardTile| t.is_interactable && t.y >= top + pad && t.y <= bot - pad;
    tiles
        .iter()
        .filter(|t| t.code == code && in_view(t))
        .min_by(|a, b| (a.y - mid).abs().total_cmp(&(b.y - mid).abs()))
        .or_else(|| {
            tiles
                .iter()
                .filter(|t| t.code == code)
                .min_by(|a, b| (a.y - mid).abs().total_cmp(&(b.y - mid).abs()))
        })
}

/// Pure decision function for applying one queued `F11` Pre-Fight Deck/Backpack/VoidStone step.
pub fn decide_prefight_apply_step(
    st: &LiveBattleState,
    op: &PrefightApplyOp,
) -> PrefightMouseAction {
    // 1. Check if already satisfied in live `PLAYERRUN` RAM!
    match op {
        PrefightApplyOp::DeckToBackpack { code, expected_deck_count, .. } => {
            if count_code(&st.deck, code) <= *expected_deck_count {
                return PrefightMouseAction::AlreadyDone;
            }
        }
        PrefightApplyOp::BackpackToDeck { code, expected_deck_count, .. } => {
            if count_code(&st.deck, code) >= *expected_deck_count {
                return PrefightMouseAction::AlreadyDone;
            }
        }
        PrefightApplyOp::SocketStone { stone_id, expected_stone_count, .. } => {
            if count_code(&st.loose_void_stones, stone_id) <= *expected_stone_count {
                return PrefightMouseAction::AlreadyDone;
            }
        }
    }

    if st.ui_disabled {
        return PrefightMouseAction::Wait;
    }

    // 2. If pressed on `rm_prefight`, automatically click the live `obj_ui_deck` button to open Deck Manager!
    if st.room_name == "rm_prefight" || st.room_name == "rm_thevault_preview" {
        if let Some([bx, by]) = st.deck_button_xy {
            return PrefightMouseAction::Click {
                gx: bx,
                gy: by,
                label: "Open Deck Manager".into(),
            };
        }
        return PrefightMouseAction::Wait;
    }

    if st.room_name != "rm_deckmanager" {
        return PrefightMouseAction::Skip("Left Deck Manager".into());
    }

    // 3. Exact Deck (`0..x1`) & Backpack (`x1..x2`) zone geometry from `obj_deckmanager_ini`
    let w = st.screen_w.max(1280.0);
    let h = st.screen_h.max(720.0);
    let x1 = if st.dm_x1 > 40.0 { st.dm_x1 } else { w * 0.27 };
    let x2 = if st.dm_x2 > x1 + 80.0 { st.dm_x2 } else { w * 0.84 };
    let top = if st.dm_top > 1.0 { st.dm_top } else { h * 0.16 };
    let bot = if st.dm_bottom > top + 100.0 { st.dm_bottom } else { h * 0.88 };
    let mid_y = (top + bot) * 0.5;
    let deck_drop_x = (x1 * 0.5).clamp(40.0, w - 40.0);
    let bp_drop_x = ((x1 + x2) * 0.5).clamp(40.0, w - 40.0);

    match op {
        PrefightApplyOp::DeckToBackpack { code, name, .. } => {
            let Some(tile) = pick_best_tile(&st.dm_deck_tiles, code, top, bot, 24.0) else {
                return PrefightMouseAction::Skip(format!("{name} not found in Deck"));
            };
            if !tile.is_interactable || tile.y < top + 24.0 || tile.y > bot - 24.0 {
                let delta = if tile.y < top + 24.0 { 120 } else { -120 };
                return PrefightMouseAction::Scroll {
                    gx: deck_drop_x,
                    gy: mid_y,
                    delta,
                    label: format!("Scroll Deck -> {name}"),
                };
            }
            PrefightMouseAction::Drag {
                x0: tile.x,
                y0: tile.y,
                x1: bp_drop_x,
                y1: mid_y,
                label: format!("Out: {name}"),
            }
        }
        PrefightApplyOp::BackpackToDeck { code, name, .. } => {
            let Some(card) = pick_best_tile(&st.dm_bp_cards, code, top, bot, 52.0) else {
                return PrefightMouseAction::Skip(format!("{name} hidden/filtered in Backpack"));
            };
            if !card.is_interactable || card.y < top + 52.0 || card.y > bot - 52.0 {
                let delta = if card.y < top + 52.0 { 120 } else { -120 };
                return PrefightMouseAction::Scroll {
                    gx: bp_drop_x,
                    gy: mid_y,
                    delta,
                    label: format!("Scroll BP -> {name}"),
                };
            }
            PrefightMouseAction::Drag {
                x0: card.x,
                y0: card.y,
                x1: deck_drop_x,
                y1: mid_y,
                label: format!("In: {name}"),
            }
        }
        PrefightApplyOp::SocketStone {
            stone_id,
            stone_name,
            target_code,
            target_name,
            ..
        } => {
            let Some(stone) = st.dm_void_stones.iter().find(|s| s.stone_id == *stone_id && s.count > 0) else {
                return PrefightMouseAction::Skip(format!("{stone_name} not visible"));
            };
            let Some(tile) = pick_best_tile(&st.dm_deck_tiles, target_code, top, bot, 24.0) else {
                return PrefightMouseAction::Skip(format!("{target_name} not in Deck"));
            };
            if !tile.is_interactable || tile.y < top + 24.0 || tile.y > bot - 24.0 {
                let delta = if tile.y < top + 24.0 { 120 } else { -120 };
                return PrefightMouseAction::Scroll {
                    gx: deck_drop_x,
                    gy: mid_y,
                    delta,
                    label: format!("Scroll Deck -> {target_name}"),
                };
            }
            PrefightMouseAction::Drag {
                x0: stone.x,
                y0: stone.y,
                x1: tile.x,
                y1: tile.y,
                label: format!("Socket {stone_name} -> {target_name}"),
            }
        }
    }
}

/// Execute the next queued `F11` Pre-Fight Deck Manager action (or advance/finish the queue).
/// Returns `true` if a mouse action fired or queue state changed (caller should force RAM poll).
pub fn execute_next_prefight_step(
    st: &LiveBattleState,
    rect: Rect,
    ap: &mut AutoplayState,
) -> bool {
    if ap.prefight_queue.is_empty() {
        return false;
    }
    if unsafe { (GetAsyncKeyState(VK_LBUTTON) as u16 & 0x8000) != 0 } {
        return false;
    }

    // Pop any completed or un-applicable ops immediately
    let mut popped_any = false;
    while let Some(front) = ap.prefight_queue.front().cloned() {
        match decide_prefight_apply_step(st, &front) {
            PrefightMouseAction::AlreadyDone => {
                ap.prefight_queue.pop_front();
                ap.prefight_op_retries = 0;
                ap.prefight_scrolls = 0;
                popped_any = true;
            }
            PrefightMouseAction::Skip(msg) => {
                eprintln!("[votv_solver] Pre-Fight apply skipped step: {msg}");
                ap.prefight_queue.pop_front();
                ap.prefight_op_retries = 0;
                ap.prefight_scrolls = 0;
                popped_any = true;
            }
            _ => break,
        }
    }

    if ap.prefight_queue.is_empty() {
        ap.status_text = "PRE-FIGHT APPLIED ✓".to_string();
        return true;
    }

    // Pace mouse actions using the Speed Slider (scrolls run slightly brisker)
    let min_gap = (step_delay_ms(ap.speed) * 3 / 4).max(70);
    if ap.last_action_at.elapsed() < Duration::from_millis(min_gap) {
        return popped_any;
    }

    let Some(front) = ap.prefight_queue.front().cloned() else {
        return popped_any;
    };
    let act = decide_prefight_apply_step(st, &front);
    let rem = ap.prefight_queue.len();
    let sw = st.screen_w.max(1280.0);
    let sh = st.screen_h.max(720.0);

    match act {
        PrefightMouseAction::AlreadyDone | PrefightMouseAction::Skip(_) => popped_any,
        PrefightMouseAction::Wait => popped_any,
        PrefightMouseAction::Click { gx, gy, label } => {
            ap.prefight_op_retries = ap.prefight_op_retries.saturating_add(1);
            if ap.prefight_op_retries > 5 {
                ap.cancel_prefight_apply(Some("PRE-FIGHT: Open Deck Mgr manually"));
                return true;
            }
            let (sx, sy) = gui_to_screen(gx, gy, sw, sh, rect);
            ap.status_text = format!("F11: {label} ({rem} left)");
            let ok = click_at(sx, sy, click_hold_ms(ap.speed));
            ap.last_action_at = Instant::now();
            if !ok {
                ap.cancel_prefight_apply(Some("STOPPED (Esc/F9)"));
            }
            true
        }
        PrefightMouseAction::Scroll { gx, gy, delta, label } => {
            ap.prefight_scrolls = ap.prefight_scrolls.saturating_add(1);
            if ap.prefight_scrolls > 14 {
                ap.prefight_queue.pop_front();
                ap.prefight_scrolls = 0;
                ap.prefight_op_retries = 0;
                return true;
            }
            let (sx, sy) = gui_to_screen(gx, gy, sw, sh, rect);
            ap.status_text = format!("F11: {label}");
            let ok = scroll_wheel_at(sx, sy, delta);
            ap.last_action_at = Instant::now();
            if !ok {
                ap.cancel_prefight_apply(Some("STOPPED (Esc/F9)"));
            }
            true
        }
        PrefightMouseAction::Drag { x0, y0, x1, y1, label } => {
            ap.prefight_op_retries = ap.prefight_op_retries.saturating_add(1);
            if ap.prefight_op_retries > 4 {
                eprintln!("[votv_solver] Pre-Fight drag did not apply after retries ({label}); skipping.");
                ap.prefight_queue.pop_front();
                ap.prefight_op_retries = 0;
                ap.prefight_scrolls = 0;
                return true;
            }
            let (sx0, sy0) = gui_to_screen(x0, y0, sw, sh, rect);
            let (sx1, sy1) = gui_to_screen(x1, y1, sw, sh, rect);
            ap.status_text = format!("F11: {label} ({rem} left)");
            let ok = drag_smooth(sx0, sy0, sx1, sy1, ap.speed);
            ap.last_action_at = Instant::now();
            if !ok {
                ap.cancel_prefight_apply(Some("STOPPED (Esc/F9)"));
            }
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_slider_round_trip_and_clamping() {
        assert!((slider_t_to_speed(0.0) - MIN_SPEED).abs() < 0.06);
        assert!((slider_t_to_speed(1.0) - MAX_SPEED).abs() < 0.06);
        for &sp in &[0.25f32, 0.5, 1.0, 1.5, 2.0, 3.0, 5.0] {
            let t = speed_to_slider_t(sp);
            let back = slider_t_to_speed(t);
            assert!(
                (back - sp).abs() <= 0.06,
                "Speed round-trip drifted: {sp} -> t={t} -> {back}"
            );
        }
        assert_eq!(clamp_speed(0.01), MIN_SPEED);
        assert_eq!(clamp_speed(99.0), MAX_SPEED);
        assert_eq!(clamp_speed(f32::NAN), 1.0);
    }

    #[test]
    fn timing_scales_monotonically_faster_with_speed_slider() {
        assert!(step_delay_ms(0.25) > step_delay_ms(1.0));
        assert!(step_delay_ms(1.0) > step_delay_ms(2.5));
        assert!(step_delay_ms(2.5) > step_delay_ms(5.0));
        assert!(drag_duration_ms(0.25) > drag_duration_ms(1.0));
        assert!(drag_duration_ms(1.0) > drag_duration_ms(5.0));
        assert!(drag_steps(0.25) >= drag_steps(1.0));
        assert!(drag_steps(1.0) >= drag_steps(5.0));
        // Safe minimums so GameMaker never drops input frames at 5.0x turbo!
        assert!(step_delay_ms(5.0) >= 55);
        assert!(drag_duration_ms(5.0) >= 45);
        assert!(click_hold_ms(5.0) >= 28);
        assert!(hover_dwell_ms(5.0) >= 38);
        assert!(hover_dwell_ms(0.25) > hover_dwell_ms(5.0));
    }

    #[test]
    fn compute_play_drop_gui_clamps_rightmost_enemy_outside_purge_zone() {
        use crate::mem::LiveEnemy;
        let mut st = LiveBattleState {
            screen_w: 1920.0,
            screen_h: 1080.0,
            setting_purge_zone: true,
            enemies: vec![
                LiveEnemy { x: 1620.0, y: 500.0, ..Default::default() }, // inside x >= 0.80*1920 (1536) purge zone!
            ],
            ..Default::default()
        };
        let [gx, gy] = compute_play_drop_gui(&st, Some(0), None);
        assert!(gx < 1920.0 * 0.80, "drop x={gx} must stay strictly left of purge zone (1536)");
        assert!(gy < 1080.0 * 0.75, "drop y={gy} must stay strictly above 0.75*H play line");

        // When purge zone is disabled, targeting rightmost enemy does not need x clamp
        st.setting_purge_zone = false;
        let [gx2, _] = compute_play_drop_gui(&st, Some(0), None);
        assert!((gx2 - 1620.0).abs() < 1.0);
    }

    #[test]
    fn gui_to_screen_scales_to_arbitrary_window_rect() {
        let rect = Rect { left: 100, top: 50, right: 1380, bottom: 770 }; // 1280x720 offset window
        let (x, y) = gui_to_screen(960.0, 540.0, 1920.0, 1080.0, rect);
        assert_eq!((x, y), (740, 410));
    }

    #[test]
    fn player_action_gating_and_autoplay_state_transitions() {
        let mut st = LiveBattleState::default();
        assert!(!st.is_ready_for_player_action(), "must block when not in battle");

        st.in_battle = true;
        st.game_state_type = 0; // GameState_PlayerBattle
        assert!(st.is_ready_for_player_action(), "must allow idle PlayerBattle");

        st.game_state_resolving = true;
        assert!(!st.is_ready_for_player_action(), "must block while resolving");
        st.game_state_resolving = false;

        st.game_state_queue_len = 2;
        assert!(!st.is_ready_for_player_action(), "must block with queued game states");
        st.game_state_queue_len = 0;

        st.ui_disabled = true;
        assert!(!st.is_ready_for_player_action(), "must block when UI layer is disabled");
        st.ui_disabled = false;

        st.game_state_type = 10; // PlayerDiscard (handled by prompt handler, not normal action)
        assert!(!st.is_ready_for_player_action(), "must block non-PlayerBattle states");

        let mut ap = AutoplayState::new(false, 2.5);
        assert!(!ap.enabled);
        assert!(ap.hud_visible, "HUD must default to visible");
        assert!((ap.speed - 2.5).abs() < 1e-4);
        ap.set_enabled(true, None);
        assert!(ap.enabled);
        assert!(ap.status_text.contains("2.50x"));
        ap.set_speed(10.0);
        assert_eq!(ap.speed, MAX_SPEED);
        ap.set_enabled(false, Some("STOPPED (Esc/F9)"));
        assert!(!ap.enabled);
        assert!(ap.status_text.contains("STOPPED"));
    }

    #[test]
    fn interactive_prompt_handles_discard_scroll_pet_weave_and_pet_select_proceed() {
        use crate::gamedata::DEFAULT_GAME_DIR;
        use crate::mem::{LiveCard, LiveCardTile, LivePet};
        use std::path::Path;

        let db = GameDb::load_from_dir(Path::new(DEFAULT_GAME_DIR)).expect("load GameDb");

        // 1. State 12 (`CardDiscard`): skips `hand_selected == true` card, clicks lowest-value unselected card!
        let mut st = LiveBattleState {
            in_battle: true,
            screen_w: 1920.0,
            screen_h: 1080.0,
            game_state_type: 12,
            hand: vec![
                LiveCard { code: "950[0]".into(), id: "950".into(), name: "Void".into(), hand_selected: true, x: 400.0, y: 900.0, ..Default::default() },
                LiveCard { code: "002[0]".into(), id: "002".into(), name: "Smash".into(), hand_selected: false, x: 600.0, y: 900.0, ..Default::default() },
                LiveCard { code: "001[1]".into(), id: "001".into(), name: "Slash+".into(), hand_selected: false, x: 800.0, y: 900.0, ..Default::default() },
            ],
            ..Default::default()
        };
        let act = decide_interactive_prompt(&st, false, &db);
        assert!(matches!(act, Some(PromptAction::Click { gx, .. }) if (gx - 600.0).abs() < 1.0), "must skip hand_selected Void and click Smash");

        // 2. State 17 (`CardSelect`): scrolls when best tile is outside `[deckviewer_y1, deckviewer_y2]`, clicks once in view!
        st.game_state_type = 17;
        st.deckviewer_type = "vision".into();
        st.deckviewer_y1 = 160.0;
        st.deckviewer_y2 = 820.0;
        st.deckviewer_cards = vec![
            LiveCardTile { code: "002[0]".into(), is_interactable: true, x: 500.0, y: 400.0 },
            LiveCardTile { code: "001[1]".into(), is_interactable: true, x: 700.0, y: 980.0 }, // off-screen below!
        ];
        let act_scroll = decide_interactive_prompt(&st, false, &db);
        assert!(matches!(act_scroll, Some(PromptAction::Scroll { delta, .. }) if delta < 0), "must scroll down toward off-screen best card");
        st.deckviewer_cards[1].y = 500.0; // now scrolled into view!
        let act_click = decide_interactive_prompt(&st, false, &db);
        assert!(matches!(act_click, Some(PromptAction::Click { gx, gy, .. }) if (gx - 700.0).abs() < 1.0 && (gy - 500.0).abs() < 1.0));

        // 3. State 22 (`Pet_Weave`): chooses lowest-AP pet to replace when all 3 slots are full!
        st.game_state_type = 22;
        st.pets = vec![
            LivePet { slot: 0, name: "Big".into(), ap: 12, x: 350.0, y: 620.0, ..Default::default() },
            LivePet { slot: 1, name: "Small".into(), ap: 3, x: 460.0, y: 620.0, ..Default::default() },
            LivePet { slot: 2, name: "Mid".into(), ap: 7, x: 570.0, y: 620.0, ..Default::default() },
        ];
        let act_weave = decide_interactive_prompt(&st, false, &db);
        assert!(matches!(act_weave, Some(PromptAction::Click { gx, .. }) if (gx - 460.0).abs() < 1.0), "Pet_Weave must replace lowest-AP pet");

        // 4. State 23 (`Pet_Select`): clicks highest-AP pet first, then clicks `button_end_pet_select` ("Proceed") when needed!
        st.game_state_type = 23;
        st.pet_select_end_xy = Some([960.0, 820.0]);
        let act_pet = decide_interactive_prompt(&st, false, &db);
        assert!(matches!(act_pet, Some(PromptAction::Click { gx, .. }) if (gx - 350.0).abs() < 1.0), "Pet_Select must pick highest-AP pet");
        let act_proceed = decide_interactive_prompt(&st, true, &db);
        assert!(matches!(act_proceed, Some(PromptAction::Click { gx, gy, .. }) if (gx - 960.0).abs() < 1.0 && (gy - 820.0).abs() < 1.0), "Pet_Select must click Proceed button when prompt remains");
    }

    #[test]
    fn speed_setting_persists_and_clamps_cleanly() {
        let tmp = std::env::temp_dir().join("votv_solver_speed_test.json");
        let _ = fs::remove_file(&tmp);
        assert_eq!(load_saved_speed_from(&tmp), None);
        save_speed_to(&tmp, 2.35);
        assert!((load_saved_speed_from(&tmp).unwrap() - 2.35).abs() < 0.01);
        save_speed_to(&tmp, 99.0);
        assert_eq!(load_saved_speed_from(&tmp), Some(MAX_SPEED));
        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn f11_prefight_apply_opens_deckmgr_scrolls_drags_swaps_and_sockets_stones() {
        use crate::mem::LiveVoidStoneUi;
        use crate::prefight::{DeckSwapRec, StoneSocketRec};

        let mut st = LiveBattleState {
            in_prefight: true,
            room_name: "rm_prefight".into(),
            screen_w: 1920.0,
            screen_h: 1080.0,
            deck: vec!["004[0]".into(), "004[0]".into(), "002[0]".into()],
            backpack: vec!["001[1]".into()],
            loose_void_stones: vec!["12".into()],
            deck_button_xy: Some([1780.0, 960.0]),
            dm_x1: 500.0,
            dm_x2: 1620.0,
            dm_top: 170.0,
            dm_bottom: 940.0,
            ..Default::default()
        };
        let pf = PrefightPlan {
            matchup_label: "Test".into(),
            is_exact_matchup: true,
            deck_size: 3,
            backpack_size: 1,
            loose_stones_count: 1,
            base_score: 0.0,
            opt_score: 100.0,
            base_proj_hp: 20.0,
            opt_proj_hp: 25.0,
            base_lethal_pct: 0.0,
            opt_lethal_pct: 25.0,
            danger_tags: vec![],
            swaps: vec![DeckSwapRec {
                out_code: Some("004[0]".into()),
                out_name: "Concentrate".into(),
                in_code: "001[1]".into(),
                in_name: "Slash+".into(),
                score_delta: 50.0,
                hp_delta: 3.0,
                reason: "Upgrade".into(),
            }],
            stone_recs: vec![StoneSocketRec {
                stone_id: "12".into(),
                stone_name: "Green Void Stone".into(),
                target_code: "001[1]".into(),
                target_name: "Slash+".into(),
                score_delta: 30.0,
                reason: "Guaranteed T1".into(),
            }],
            compute_us: 1000,
        };

        let mut ap = AutoplayState::new(false, 1.0);
        assert_eq!(ap.enqueue_prefight_plan(&st, &pf), 3);

        // 1. On `rm_prefight`: clicks live `obj_ui_deck` button to open Deck Manager!
        let op1 = ap.prefight_queue.front().unwrap().clone();
        assert!(matches!(
            decide_prefight_apply_step(&st, &op1),
            PrefightMouseAction::Click { gx, gy, .. } if (gx - 1780.0).abs() < 1.0 && (gy - 960.0).abs() < 1.0
        ));

        // 2. Inside `rm_deckmanager`: drags Deck card (`obj_card_tile`) into Backpack zone (`x1..x2`)!
        st.room_name = "rm_deckmanager".into();
        st.dm_deck_tiles = vec![
            LiveCardTile { code: "004[0]".into(), is_interactable: true, x: 250.0, y: 420.0 },
        ];
        assert!(matches!(
            decide_prefight_apply_step(&st, &op1),
            PrefightMouseAction::Drag { x0, y0, x1, .. } if (x0 - 250.0).abs() < 1.0 && (y0 - 420.0).abs() < 1.0 && x1 > 500.0 && x1 < 1620.0
        ));

        // After 1 copy of 004[0] moves to backpack, op1 reports AlreadyDone!
        st.deck.remove(0);
        assert_eq!(decide_prefight_apply_step(&st, &op1), PrefightMouseAction::AlreadyDone);
        ap.prefight_queue.pop_front();

        // 3. Off-screen Backpack card (`obj_card_base`) triggers Scroll first, then Drag into Deck zone (`0..x1`)!
        let op2 = ap.prefight_queue.front().unwrap().clone();
        st.dm_bp_cards = vec![
            LiveCardTile { code: "001[1]".into(), is_interactable: false, x: 900.0, y: 1060.0 },
        ];
        assert!(matches!(
            decide_prefight_apply_step(&st, &op2),
            PrefightMouseAction::Scroll { delta, .. } if delta < 0
        ));
        st.dm_bp_cards[0].y = 500.0;
        st.dm_bp_cards[0].is_interactable = true;
        assert!(matches!(
            decide_prefight_apply_step(&st, &op2),
            PrefightMouseAction::Drag { x0, y0, x1, .. } if (x0 - 900.0).abs() < 1.0 && (y0 - 500.0).abs() < 1.0 && x1 < 500.0
        ));
        st.deck.push("001[1]".into());
        assert_eq!(decide_prefight_apply_step(&st, &op2), PrefightMouseAction::AlreadyDone);
        ap.prefight_queue.pop_front();

        // 4. Loose Void Stone (`obj_voidstone`) drags directly onto newly added Deck tile `001[1]`!
        let op3 = ap.prefight_queue.front().unwrap().clone();
        st.dm_deck_tiles.push(LiveCardTile { code: "001[1]".into(), is_interactable: true, x: 250.0, y: 520.0 });
        st.dm_void_stones = vec![LiveVoidStoneUi { stone_id: "12".into(), count: 1, x: 1760.0, y: 310.0 }];
        assert!(matches!(
            decide_prefight_apply_step(&st, &op3),
            PrefightMouseAction::Drag { x0, y0, x1, y1, .. }
                if (x0 - 1760.0).abs() < 1.0 && (y0 - 310.0).abs() < 1.0 && (x1 - 250.0).abs() < 1.0 && (y1 - 520.0).abs() < 1.0
        ));
        st.loose_void_stones.clear();
        assert_eq!(decide_prefight_apply_step(&st, &op3), PrefightMouseAction::AlreadyDone);
    }
}
