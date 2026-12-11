//! Vault of the Void — Clairvoyant Fight Solver & Gothic-Void Overlay.
//!
//! Zero game files modified, zero DLL injection: reads live GameMaker YYC RAM
//! (`ReadProcessMemory`) including exact ordered draw pile (`deck`) and live WELL512a
//! PRNG state (`array_shuffle_ext`), solving every turn with multi-turn lookahead.

mod autoplay;
mod engine;
mod gamedata;
mod mem;
mod overlay;
mod prefight;
mod rng;

use crate::autoplay::{
    clamp_speed, execute_next_prefight_step, execute_next_step, load_saved_speed,
    save_speed_setting, AutoplayState,
};
use crate::engine::{sample_battle_state, solve_fight, FightPlan};
use crate::gamedata::{GameDb, DEFAULT_GAME_DIR};
use crate::mem::{find_votv_pid, LiveBattleState, VotvReader};
use crate::overlay::{
    enable_dpi_awareness, find_game_client_rect, render_prefight_preview_bmp, render_preview_bmp,
    LiveOverlay, OverlayAutoplayInfo, Rect,
};
use crate::prefight::{optimize_prefight, sample_prefight_state, PrefightPlan};
use std::collections::hash_map::DefaultHasher;
use std::env;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

#[link(name = "kernel32")]
extern "system" {
    fn FreeConsole() -> i32;
}

struct CliArgs {
    game_dir: PathBuf,
    bench: bool,
    verify: bool,
    dump: bool,
    launch: bool,
    no_overlay: bool,
    exit_with_game: bool,
    hide_console: bool,
    autoplay: bool,
    speed: Option<f32>,
    preview_path: Option<PathBuf>,
    preview_multiturn: bool,
    preview_prefight: bool,
}

fn parse_args() -> CliArgs {
    let mut args = CliArgs {
        game_dir: PathBuf::from(DEFAULT_GAME_DIR),
        bench: false,
        verify: false,
        dump: false,
        launch: false,
        no_overlay: false,
        exit_with_game: false,
        hide_console: false,
        autoplay: false,
        speed: None,
        preview_path: None,
        preview_multiturn: false,
        preview_prefight: false,
    };
    let mut it = env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--bench" => args.bench = true,
            "--verify" => args.verify = true,
            "--dump" => args.dump = true,
            "--launch" => args.launch = true,
            "--no-overlay" => args.no_overlay = true,
            "--exit-with-game" => args.exit_with_game = true,
            "--hide-console" => args.hide_console = true,
            "--autoplay" => args.autoplay = true,
            "--speed" => {
                if let Some(v) = it.next() {
                    match v.parse::<f32>() {
                        Ok(sp) => args.speed = Some(clamp_speed(sp)),
                        Err(_) => eprintln!("[votv_solver] Invalid --speed value '{v}' (expected 0.25..5.0); ignoring"),
                    }
                }
            }
            "--preview-multiturn" => {
                args.preview_multiturn = true;
                if let Some(p) = it.next() {
                    args.preview_path = Some(PathBuf::from(p));
                }
            }
            "--preview-prefight" => {
                args.preview_prefight = true;
                if let Some(p) = it.next() {
                    args.preview_path = Some(PathBuf::from(p));
                }
            }
            "--preview" => {
                if let Some(p) = it.next() {
                    args.preview_path = Some(PathBuf::from(p));
                }
            }
            "--game-dir" => {
                if let Some(p) = it.next() {
                    args.game_dir = PathBuf::from(p);
                }
            }
            "-h" | "--help" => {
                println!(
                    "Vault of the Void — Clairvoyant Fight Solver, Pre-Fight Optimizer & Autoplayer\n\
                     Usage: votv_solver [OPTIONS]\n\
                       --launch                  Launch VaultoftheVoid.exe if not running\n\
                       --autoplay                Start with Battle Autoplayer enabled (default: OFF)\n\
                       --speed <0.25..5.0>       Initial Autoplayer speed multiplier (default: 1.0)\n\
                       --exit-with-game          Exit automatically when VaultoftheVoid.exe closes\n\
                       --hide-console            Detach console window (for Steam launch wrapper)\n\
                       --no-overlay              Console-only mode (no Win32 overlay)\n\
                       --bench                   Run Turn-0 Lethal, Multi-Turn & Pre-Fight benchmarks\n\
                       --verify                  Attach read-only to live game, verify WELL512a & globals, exit\n\
                       --dump                    Dump live battle/pre-fight state & plan as JSON, exit\n\
                       --preview <out.bmp>       Render gothic-void overlay preview BMP (Turn-0 Lethal)\n\
                       --preview-multiturn <out> Render preview BMP (Multi-Turn Clairvoyant)\n\
                       --preview-prefight <out>  Render preview BMP (Pre-Fight Deck & Backpack Optimizer)\n\
                       --game-dir <path>         Override Vault of the Void install directory\n\
                     In-Game Controls:\n\
                       HUD Button / Speed Slider Click AUTO ON/OFF or drag the Speed Slider (0.25x-5.00x)\n\
                       F8                        Toggle Autoplayer ON/OFF\n\
                       F6 / F7                   Decrease / Increase Autoplayer speed\n\
                       F10                       Toggle HUD Overlay Show/Hide live\n\
                       F11                       Auto-apply Pre-Fight swaps & Void Stone sockets\n\
                       Esc or F9                 Emergency Stop Autoplayer / Pre-Fight apply"
                );
                std::process::exit(0);
            }
            other => {
                eprintln!("[votv_solver] Unknown flag: {other}");
            }
        }
    }
    args
}

fn state_fingerprint(st: &LiveBattleState) -> u64 {
    let mut h = DefaultHasher::new();
    st.in_battle.hash(&mut h);
    st.in_prefight.hash(&mut h);
    st.room_name.hash(&mut h);
    st.backpack.hash(&mut h);
    st.loose_void_stones.hash(&mut h);
    st.prefight_mob_name.hash(&mut h);
    st.prefight_enemies.len().hash(&mut h);
    for pe in &st.prefight_enemies {
        pe.enemy_id.hash(&mut h);
        pe.hp.hash(&mut h);
        pe.ap.hash(&mut h);
        pe.frenzy.hash(&mut h);
        pe.passive.hash(&mut h);
    }
    st.player_class.hash(&mut h);
    st.floor.hash(&mut h);
    st.is_elite.hash(&mut h);
    st.battle_round.hash(&mut h);
    st.hp.hash(&mut h);
    st.max_hp.hash(&mut h);
    st.energy.hash(&mut h);
    st.max_energy.hash(&mut h);
    st.threat.hash(&mut h);
    st.delay_block.hash(&mut h);
    st.delay_delay_block.hash(&mut h);
    st.rage.hash(&mut h);
    st.delay_rage.hash(&mut h);
    st.combo.hash(&mut h);
    st.combo_max.hash(&mut h);
    st.overcharge.hash(&mut h);
    st.soultithe.hash(&mut h);
    st.corruption.hash(&mut h);
    st.death_strike.hash(&mut h);
    st.echo_wall.hash(&mut h);
    st.zen.hash(&mut h);
    st.chain_type.hash(&mut h);
    st.chain_count.hash(&mut h);
    st.zeal.hash(&mut h);
    st.void_coins.hash(&mut h);
    st.stealth.hash(&mut h);
    st.fatigue.hash(&mut h);
    st.fumble.hash(&mut h);
    st.cripple.hash(&mut h);
    st.poison.hash(&mut h);
    st.burning.hash(&mut h);
    st.vulnerable_player.hash(&mut h);
    st.hex.hash(&mut h);
    st.stun.hash(&mut h);
    st.confuse.hash(&mut h);
    st.fear.hash(&mut h);
    st.haunted.hash(&mut h);
    st.set_up.hash(&mut h);
    st.run_seed.hash(&mut h);
    st.room_seedbump.hash(&mut h);
    st.has_battle_seed.hash(&mut h);
    st.draw_per_turn.hash(&mut h);
    st.bonus_draw.hash(&mut h);
    st.delay_draw.hash(&mut h);
    st.cards_this_round.hash(&mut h);
    st.cards_attack_this_round.hash(&mut h);
    st.cards_ability_this_round.hash(&mut h);
    st.cards_buff_this_round.hash(&mut h);
    st.cards_pet_this_round.hash(&mut h);
    st.cards_purged_this_round.hash(&mut h);
    st.cards_discarded_this_round.hash(&mut h);
    st.pets_woven_this_round.hash(&mut h);
    st.pets_unravelled_this_round.hash(&mut h);
    st.hand.len().hash(&mut h);
    for c in &st.hand {
        c.code.hash(&mut h);
        c.energy_override.hash(&mut h);
        c.foreseen.hash(&mut h);
        c.stored_value.hash(&mut h);
        c.pet_ap_buff.hash(&mut h);
        c.rebounded.hash(&mut h);
        c.volatile_card.hash(&mut h);
        c.expel.hash(&mut h);
        c.inert_active.hash(&mut h);
        c.unplayable.hash(&mut h);
        c.hand_selected.hash(&mut h);
        ((c.x.round() as i32) / 8).hash(&mut h);
        ((c.y.round() as i32) / 8).hash(&mut h);
    }
    st.deck.hash(&mut h);
    st.discard.hash(&mut h);
    st.expel.hash(&mut h);
    st.enemies.len().hash(&mut h);
    for e in &st.enemies {
        e.inst_id.hash(&mut h);
        e.enemy_id.hash(&mut h);
        e.hp.hash(&mut h);
        e.max_hp.hash(&mut h);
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
        e.minion.hash(&mut h);
        e.blessed_shield.hash(&mut h);
        e.p_shift.hash(&mut h);
        e.passive.hash(&mut h);
        e.passive_counter.hash(&mut h);
        e.ability_queued.hash(&mut h);
        e.intent_type.hash(&mut h);
        e.intent_dmg.hash(&mut h);
        e.infests.len().hash(&mut h);
        for inf in &e.infests {
            inf.key.hash(&mut h);
            inf.countdown.hash(&mut h);
            inf.value.hash(&mut h);
            inf.counter.hash(&mut h);
        }
    }
    for b in &st.buffs {
        b.id.hash(&mut h);
        b.counter.hash(&mut h);
        b.ready.hash(&mut h);
        b.extra.hash(&mut h);
        b.extra_vals.hash(&mut h);
    }
    for a in &st.artifacts {
        a.id.hash(&mut h);
        a.counter.hash(&mut h);
        a.ready.hash(&mut h);
        a.extra.hash(&mut h);
        a.extra_vals.hash(&mut h);
    }
    for p in &st.pets {
        p.slot.hash(&mut h);
        p.card_code.hash(&mut h);
        p.ap.hash(&mut h);
        p.base_ap.hash(&mut h);
        p.actions_left.hash(&mut h);
        p.max_actions.hash(&mut h);
    }
    for sp in &st.spells {
        sp.id.hash(&mut h);
        sp.cooldown.hash(&mut h);
        sp.value.hash(&mut h);
        sp.ready.hash(&mut h);
    }
    for pot in &st.potions {
        pot.id.hash(&mut h);
        pot.ready.hash(&mut h);
    }
    for z in &st.zeals {
        z.id.hash(&mut h);
        z.threshold.hash(&mut h);
        z.triggered.hash(&mut h);
    }
    if st.in_battle {
        st.well_index.hash(&mut h);
        st.well_state.hash(&mut h);
    }
    (st.screen_w.round() as i32).hash(&mut h);
    (st.screen_h.round() as i32).hash(&mut h);
    st.game_state_type.hash(&mut h);
    st.game_state_resolving.hash(&mut h);
    st.game_state_queue_len.hash(&mut h);
    st.ui_disabled.hash(&mut h);
    st.setting_purge_zone.hash(&mut h);
    st.setting_hold_end_turn.hash(&mut h);
    st.setting_click_to_play.hash(&mut h);
    st.has_card_grabbing.hash(&mut h);
    st.end_turn_disabled.hash(&mut h);
    if let Some([ex, ey]) = st.end_turn_xy {
        (ex.round() as i32).hash(&mut h);
        (ey.round() as i32).hash(&mut h);
    }
    st.pet_action_buttons.len().hash(&mut h);
    for pb in &st.pet_action_buttons {
        pb.key.hash(&mut h);
        pb.is_disabled.hash(&mut h);
    }
    st.instab_one_for_all.hash(&mut h);
    st.instab_eroding_sanity.hash(&mut h);
    st.instab_adaption.hash(&mut h);
    st.instab_what_comes_around.hash(&mut h);
    st.what_comes_around_done.hash(&mut h);
    st.deckviewer_type.hash(&mut h);
    st.deckviewer_card_count.hash(&mut h);
    st.deckviewer_cards.len().hash(&mut h);
    for dc in &st.deckviewer_cards {
        dc.code.hash(&mut h);
        dc.is_interactable.hash(&mut h);
        (dc.y.round() as i32).hash(&mut h);
    }
    if let Some([px, py]) = st.pet_select_end_xy {
        (px.round() as i32).hash(&mut h);
        (py.round() as i32).hash(&mut h);
    }
    h.finish()
}

fn print_plan(title: &str, st: &LiveBattleState, plan: &FightPlan) {
    println!("\n============================================================");
    println!("{title}");
    println!(
        "  Room: {} | Round {} | HP {}/{} | Energy {}/{} | Threat {}",
        st.room_name, st.battle_round, st.hp, st.max_hp, st.energy, st.max_energy, st.threat
    );
    let verdict = if plan.is_lethal_this_turn {
        "★ LETHAL THIS TURN ★"
    } else if plan.is_lethal_next_turn {
        "✦ LETHAL NEXT TURN ✦"
    } else {
        "◆ OPTIMAL CLAIRVOYANT LINE"
    };
    println!(
        "  Verdict: {} | Solved in {:.2} ms ({} nodes)",
        verdict,
        plan.compute_us as f64 / 1000.0,
        plan.nodes_evaluated
    );
    println!(
        "  Projected: HP {}/{} (Threat taken: {}) | Dmg: {} | Kills: {}",
        plan.projected_hp, st.max_hp, plan.projected_threat_taken, plan.projected_dmg_dealt, plan.projected_kills
    );
    println!("  Steps:");
    for s in &plan.steps {
        if s.detail.is_empty() {
            println!("    {}. {}", s.step_num, s.label);
        } else {
            println!("    {}. {}  [{}]", s.step_num, s.label, s.detail);
        }
    }
    if !plan.next_turn_preview.is_empty() {
        println!("  Clairvoyant Next Turn:");
        for (i, line) in plan.next_turn_preview.iter().enumerate() {
            println!("    T+1.{}: {}", i + 1, line);
        }
    }
    if !plan.upcoming_draws.is_empty() {
        let draws: Vec<String> = plan
            .upcoming_draws
            .iter()
            .map(|d| {
                if d.after_shuffle {
                    format!("{}:{} [SHUFFLE]", d.pos, d.card_name)
                } else {
                    format!("{}:{}", d.pos, d.card_name)
                }
            })
            .collect();
        println!("  Upcoming Draws (WELL512a): {}", draws.join(", "));
    }
    println!("============================================================");
}

fn print_prefight_plan(title: &str, st: &LiveBattleState, pf: &PrefightPlan) {
    println!("\n============================================================");
    println!("{title}");
    println!(
        "  Room: {} | Matchup: {} | Deck: {}/20 | Backpack: {} | Loose Stones: {}",
        st.room_name, pf.matchup_label, pf.deck_size, pf.backpack_size, pf.loose_stones_count
    );
    println!(
        "  Solved in {:.2} ms | Projected 2T HP: {:.1} -> {:.1} | 2T Lethal: {:.0}% -> {:.0}%",
        pf.compute_us as f64 / 1000.0,
        pf.base_proj_hp,
        pf.opt_proj_hp,
        pf.base_lethal_pct,
        pf.opt_lethal_pct
    );
    if !pf.danger_tags.is_empty() {
        println!("  Matchup Alerts: {}", pf.danger_tags.join(" | "));
    }
    if pf.swaps.is_empty() {
        println!("  Swaps: Current 20-card deck is already optimal.");
    } else {
        println!("  Recommended Backpack <-> Deck Swaps:");
        for (i, sw) in pf.swaps.iter().enumerate() {
            println!(
                "    {}. {} -> {}  [{} | +{:.0} EV, {:+.1} HP]",
                i + 1,
                sw.out_name,
                sw.in_name,
                sw.reason,
                sw.score_delta,
                sw.hp_delta
            );
        }
    }
    if !pf.stone_recs.is_empty() {
        println!("  Recommended Void Stone Sockets:");
        for sr in &pf.stone_recs {
            println!("    - {} -> {}  [{}]", sr.stone_name, sr.target_name, sr.reason);
        }
    }
    println!("============================================================");
}

fn ensure_launched(game_dir: &Path) {
    if find_votv_pid().is_some() {
        return;
    }
    let exe = game_dir.join("VaultoftheVoid.exe");
    println!("[votv_solver] Launching {} ...", exe.display());
    if let Err(e) = Command::new(&exe).current_dir(game_dir).spawn() {
        eprintln!("[votv_solver] Failed to launch VaultoftheVoid.exe: {e}");
    }
}

fn attach_with_wait(game_dir: &Path, timeout_secs: u64) -> Result<VotvReader, String> {
    let deadline = std::time::Instant::now() + Duration::from_secs(timeout_secs);
    let mut last_err = String::from("VaultoftheVoid.exe not found");
    while std::time::Instant::now() < deadline {
        match VotvReader::attach(game_dir) {
            Ok(reader) => {
                // Verify var map is initialized (process may still be booting)
                if reader.var_names.len() > 1000 {
                    return Ok(reader);
                }
                last_err = format!(
                    "Process PID {} still initializing ({} vars)",
                    reader.pid,
                    reader.var_names.len()
                );
            }
            Err(e) => last_err = e,
        }
        thread::sleep(Duration::from_millis(500));
    }
    Err(last_err)
}

fn run_bench(db: &GameDb) {
    println!(
        "[votv_solver] Loaded FULL GameDb: {} cards, {} buffs, {} items, {} spells, {} potions, {} void stones, {} zeals, {} enemies, {} enemy abilities, {} challenge coins",
        db.cards.len(),
        db.buffs.len(),
        db.items.len(),
        db.spells.len(),
        db.potions.len(),
        db.void_stones.len(),
        db.zeals.len(),
        db.enemies.len(),
        db.enemy_abilities.len(),
        db.challenge_coins.len()
    );
    let st_lethal = sample_battle_state(db);
    let plan_lethal = solve_fight(&st_lethal, db);
    print_plan("BENCHMARK 1 — TURN-0 LETHAL (SPELL + RAGE + COMBO + PURGE)", &st_lethal, &plan_lethal);

    let mut st_multi = sample_battle_state(db);
    st_multi.enemies[0].hp = 55;
    st_multi.enemies[0].max_hp = 55;
    st_multi.enemies[1].hp = 35;
    st_multi.enemies[1].max_hp = 35;
    st_multi.potions.clear();
    let plan_multi = solve_fight(&st_multi, db);
    print_plan("BENCHMARK 2 — MULTI-TURN CLAIRVOYANT (THREAT BLOCK + TURN+1 LETHAL)", &st_multi, &plan_multi);

    let st_pre = sample_prefight_state(db);
    let pf_plan = optimize_prefight(&st_pre, db);
    print_prefight_plan("BENCHMARK 3 — PRE-FIGHT DECK, BACKPACK & VOID STONE OPTIMIZER", &st_pre, &pf_plan);
}

fn run_preview(db: &GameDb, out_path: &Path, multiturn: bool, prefight_mode: bool, speed: f32) -> Result<(), String> {
    let sp = clamp_speed(speed);
    let ap_info = OverlayAutoplayInfo {
        enabled: !prefight_mode,
        speed: sp,
        status_text: if prefight_mode {
            "AUTO OFF (F8)".to_string()
        } else {
            format!("AUTO ON ({:.2}x)", sp)
        },
    };
    if prefight_mode {
        let st = sample_prefight_state(db);
        let pf = optimize_prefight(&st, db);
        render_prefight_preview_bmp(&st, &pf, &ap_info, out_path)?;
        println!(
            "[votv_solver] Rendered 1920x1080 Pre-Fight Optimizer preview to {} ({:.2} ms solve)",
            out_path.display(),
            pf.compute_us as f64 / 1000.0
        );
        return Ok(());
    }
    let mut st = sample_battle_state(db);
    if multiturn {
        st.enemies[0].hp = 55;
        st.enemies[0].max_hp = 55;
        st.enemies[1].hp = 35;
        st.enemies[1].max_hp = 35;
        st.potions.clear();
    }
    let plan = solve_fight(&st, db);
    render_preview_bmp(&st, &plan, &ap_info, out_path)?;
    println!(
        "[votv_solver] Rendered 1920x1080 overlay preview to {} ({:.2} ms solve)",
        out_path.display(),
        plan.compute_us as f64 / 1000.0
    );
    Ok(())
}

fn run_verify(game_dir: &Path, db: &GameDb, launch: bool) -> Result<(), String> {
    if launch {
        ensure_launched(game_dir);
    }
    let reader = attach_with_wait(game_dir, if launch { 20 } else { 3 })?;
    let (well, seed) = reader.read_well512();
    let snap = reader.snapshot(db);
    println!("[votv_solver] LIVE READ-ONLY ATTACH VERIFIED:");
    println!("  PID:          {}", reader.pid);
    println!("  ImageBase:    0x{:X}", reader.base);
    println!(
        "  PE Build:     timestamp=0x{:08X} size=0x{:X} (rva_safe={})",
        reader.pe_timestamp,
        reader.pe_size_of_image,
        reader.is_safe_for_autoplay()
    );
    if let Some(ref w) = reader.build_warning {
        println!("  Build Note:   {w}");
    }
    println!("  GML VarNames: {}", reader.var_names.len());
    println!("  Rooms / Objs: {} / {}", reader.room_names.len(), reader.obj_names.len());
    println!(
        "  WELL512a:     seed={} index={} state[0..4]={:?}",
        seed,
        well.index,
        &well.state[0..4]
    );
    println!(
        "  Current Room: {} (in_battle={}, in_prefight={}) | Hand={} Deck={} Backpack={} Stones={} Enemies={}",
        snap.room_name,
        snap.in_battle,
        snap.in_prefight,
        snap.hand.len(),
        snap.deck.len(),
        snap.backpack.len(),
        snap.loose_void_stones.len(),
        if snap.in_battle { snap.enemies.len() } else { snap.prefight_enemies.len() }
    );
    if snap.in_battle {
        let plan = solve_fight(&snap, db);
        print_plan("LIVE BATTLE SOLVE", &snap, &plan);
    } else if snap.in_prefight && !snap.deck.is_empty() {
        let pf = optimize_prefight(&snap, db);
        print_prefight_plan("LIVE PRE-FIGHT OPTIMIZER", &snap, &pf);
    }
    Ok(())
}

fn run_dump(game_dir: &Path, db: &GameDb) -> Result<(), String> {
    let reader = attach_with_wait(game_dir, 3)?;
    let snap = reader.snapshot(db);
    let plan = if snap.in_battle {
        Some(solve_fight(&snap, db))
    } else {
        None
    };
    let prefight_plan = if snap.in_prefight && !snap.in_battle && !snap.deck.is_empty() {
        Some(optimize_prefight(&snap, db))
    } else {
        None
    };
    let payload = serde_json::json!({
        "pid": reader.pid,
        "base": format!("0x{:X}", reader.base),
        "var_names_count": reader.var_names.len(),
        "state": snap,
        "plan": plan,
        "prefight_plan": prefight_plan,
    });
    let out = serde_json::to_string_pretty(&payload).map_err(|e| format!("json: {e}"))?;
    println!("{out}");
    Ok(())
}

fn run_live_loop(args: &CliArgs, db: &GameDb) -> Result<(), String> {
    if args.hide_console {
        unsafe { FreeConsole() };
    }
    if args.launch {
        ensure_launched(&args.game_dir);
    }

    let initial_speed = args.speed.or_else(load_saved_speed).unwrap_or(1.0);
    let mut ap = AutoplayState::new(args.autoplay, initial_speed);
    let mut saved_speed = ap.speed;
    let mut overlay = if args.no_overlay {
        None
    } else {
        match LiveOverlay::create(ap.enabled, ap.speed) {
            Ok(ov) => Some(ov),
            Err(e) => {
                eprintln!("[votv_solver] Overlay creation failed ({e}); continuing in console mode.");
                None
            }
        }
    };

    println!(
        "[votv_solver] Clairvoyant Solver & Autoplayer active ({} cards loaded | Autoplay: {} @ {:.2}x).",
        db.cards.len(),
        if ap.enabled { "ON" } else { "OFF" },
        ap.speed
    );
    println!(
        "[votv_solver] Hotkeys: F8 Auto ON/OFF | F6/F7 speed -/+ | F10 Show/Hide HUD | F11 Apply Pre-Fight | Esc/F9 stop."
    );

    let mut reader: Option<VotvReader> = None;
    let mut ever_attached = false;
    let start_time = Instant::now();
    let mut lost_since: Option<Instant> = None;
    let mut last_fp: u64 = 0;
    let mut last_rendered_fp: u64 = 0;
    let mut last_rect: Option<Rect> = None;
    let mut last_plan: Option<FightPlan> = None;
    let mut last_prefight: Option<PrefightPlan> = None;
    let mut last_state: Option<LiveBattleState> = None;
    let mut last_printed_summary: String = String::new();
    let mut last_hud_visible = ap.hud_visible;
    let mut last_wait_diag_at = Instant::now() - Duration::from_secs(10);
    let mut was_in_battle = false;
    let mut last_ram_poll = Instant::now() - Duration::from_secs(1);
    let mut force_ram_poll = true;
    let mut last_ap_key: (bool, i32, String) = (
        ap.enabled,
        (ap.speed * 100.0).round() as i32,
        ap.status_text.clone(),
    );

    loop {
        // 1. Poll global hotkeys (40 Hz) for instant F8 / F6 / F7 / F10 / F11 / Esc / F9 response
        if ap.poll_hotkeys() {
            if (ap.speed - saved_speed).abs() >= 0.005 {
                save_speed_setting(ap.speed);
                saved_speed = ap.speed;
            }
            if ap.prefight_apply_pressed {
                ap.prefight_apply_pressed = false;
                if ap.is_applying_prefight() {
                    ap.cancel_prefight_apply(Some("F11 CANCELLED"));
                    println!("[votv_solver] F11: Cancelled Pre-Fight auto-apply.");
                } else if reader.as_ref().is_some_and(|r| !r.is_safe_for_autoplay()) {
                    ap.status_text = "Game updated — RVAs shifted".to_string();
                } else if let (Some(ref st), Some(ref pf)) = (&last_state, &last_prefight) {
                    if st.in_prefight && !st.in_battle {
                        let queued = ap.enqueue_prefight_plan(st, pf);
                        if queued == 0 {
                            ap.status_text = "DECK ALREADY OPTIMAL ✓".to_string();
                            println!("[votv_solver] F11: Current deck is already optimal.");
                        } else {
                            force_ram_poll = true;
                            println!(
                                "[votv_solver] F11: Applying {queued} Pre-Fight Deck/Stone steps (press F11 or Esc to cancel)..."
                            );
                        }
                    }
                } else {
                    println!("[votv_solver] F11: Enter Pre-Fight or Deck Manager to apply deck suggestions.");
                }
            } else if ap.hud_visible != last_hud_visible {
                last_hud_visible = ap.hud_visible;
                if !ap.hud_visible {
                    if let Some(ref mut ov) = overlay {
                        ov.hide();
                    }
                    println!("[votv_solver] HUD hidden (press F10 to show)");
                } else {
                    last_rendered_fp = 0;
                    force_ram_poll = true;
                    println!("[votv_solver] HUD shown (press F10 to hide)");
                }
            } else {
                println!(
                    "[votv_solver] Autoplayer: {} ({:.2}x) — {}",
                    if ap.enabled { "ON" } else { "OFF" },
                    ap.speed,
                    ap.status_text
                );
            }
        }

        // 2. Poll interactive HUD button + Speed Slider events (40 Hz smooth dragging)
        let mut dragging_slider = false;
        if let Some(ref mut ov) = overlay {
            if let Some((en, sp, is_drag)) = ov.poll_ui_events() {
                dragging_slider = is_drag;
                if en != ap.enabled {
                    ap.set_enabled(en, None);
                    if en {
                        // Brief grace pause so the user's HUD click is cleanly released before SendInput acts
                        ap.last_action_at = Instant::now();
                    }
                    println!(
                        "[votv_solver] Autoplayer {} via HUD ({:.2}x)",
                        if en { "ENABLED" } else { "DISABLED" },
                        sp
                    );
                }
                if (sp - ap.speed).abs() >= 0.005 {
                    ap.set_speed(sp);
                }
                if !is_drag && (ap.speed - saved_speed).abs() >= 0.005 {
                    save_speed_setting(ap.speed);
                    saved_speed = ap.speed;
                }
                last_ap_key = (
                    ap.enabled,
                    (ap.speed * 100.0).round() as i32,
                    ap.status_text.clone(),
                );
            } else {
                dragging_slider = ov.is_dragging_slider();
                if !dragging_slider && (ap.speed - saved_speed).abs() >= 0.005 {
                    save_speed_setting(ap.speed);
                    saved_speed = ap.speed;
                }
            }
        }

        // 3. Throttled RAM attach / snapshot (~90ms, or immediately after an autoplay step)
        if force_ram_poll || last_ram_poll.elapsed() >= Duration::from_millis(90) {
            force_ram_poll = false;
            last_ram_poll = Instant::now();

            // Attach or re-attach if needed
            if reader.is_none() {
                if let Ok(r) = VotvReader::attach(&args.game_dir) {
                    if r.var_names.len() > 1000 || r.rva_mismatch {
                        println!(
                            "[votv_solver] Attached read-only to VaultoftheVoid.exe (PID {}, base 0x{:X}, {} GML vars)",
                            r.pid,
                            r.base,
                            r.var_names.len()
                        );
                        if let Some(ref w) = r.build_warning {
                            eprintln!("[votv_solver] WARNING: {w}");
                        }
                        if !r.is_safe_for_autoplay() && ap.enabled {
                            ap.set_enabled(false, Some("Game updated — RVAs shifted"));
                        }
                        reader = Some(r);
                        ever_attached = true;
                        lost_since = None;
                        last_fp = 0;
                    }
                } else if args.exit_with_game {
                    // Exit cleanly if the game never appeared within 45s or closed for > 3s
                    if !ever_attached && start_time.elapsed() > Duration::from_secs(45) {
                        println!("[votv_solver] VaultoftheVoid.exe did not start within 45s; exiting.");
                        return Ok(());
                    }
                    if ever_attached {
                        let since = lost_since.get_or_insert_with(Instant::now);
                        if since.elapsed() > Duration::from_secs(3) && find_votv_pid().is_none() {
                            println!("[votv_solver] VaultoftheVoid.exe closed; exiting solver.");
                            return Ok(());
                        }
                    }
                }
            }

            if let Some(ref mut r) = reader {
                if !r.is_alive() {
                    println!("[votv_solver] VaultoftheVoid.exe disconnected...");
                    reader = None;
                    lost_since = Some(Instant::now());
                    last_state = None;
                    last_plan = None;
                    last_prefight = None;
                    last_fp = 0;
                    last_rendered_fp = 0;
                    last_rect = None;
                    was_in_battle = false;
                    ap.cancel_prefight_apply(None);
                    ap.last_acted_fp = 0;
                    ap.same_fp_retries = 0;
                    if let Some(ref mut ov) = overlay {
                        ov.hide();
                    }
                } else {
                    r.refresh_var_names_if_needed();
                    let rect = find_game_client_rect(r.pid);
                    let snap = r.snapshot(db);
                    let fp = state_fingerprint(&snap);

                    if was_in_battle && !snap.in_battle {
                        ap.last_acted_fp = 0;
                        ap.same_fp_retries = 0;
                        if ap.enabled {
                            ap.status_text = format!("AUTO ON ({:.2}x) · Standby", ap.speed);
                        }
                    }
                    if (!snap.in_prefight || snap.in_battle) && ap.is_applying_prefight() {
                        ap.cancel_prefight_apply(None);
                    }
                    was_in_battle = snap.in_battle;

                    if fp != last_fp {
                        last_fp = fp;
                        if snap.in_battle && !snap.enemies.is_empty() {
                            let plan = solve_fight(&snap, db);
                            let summary = format!(
                                "R{}|HP{}|E{}|{}",
                                snap.battle_round,
                                snap.hp,
                                snap.energy,
                                plan.steps
                                    .iter()
                                    .map(|s| s.label.as_str())
                                    .collect::<Vec<_>>()
                                    .join(">")
                            );
                            if summary != last_printed_summary {
                                print_plan("LIVE CLAIRVOYANT PLAN", &snap, &plan);
                                last_printed_summary = summary;
                            }
                            last_plan = Some(plan);
                            last_prefight = None;
                        } else if snap.in_prefight && !snap.deck.is_empty() {
                            last_plan = None;
                            // Skip expensive re-optimization mid-F11 swap queue; recompute once the queue finishes!
                            if !ap.is_applying_prefight() {
                                let pf = optimize_prefight(&snap, db);
                                let summary = format!(
                                    "PRE|{}|{}|{}|{}",
                                    snap.room_name,
                                    pf.matchup_label,
                                    pf.swaps
                                        .iter()
                                        .map(|s| format!("{}->{}", s.out_name, s.in_name))
                                        .collect::<Vec<_>>()
                                        .join(","),
                                    pf.stone_recs
                                        .iter()
                                        .map(|s| format!("{}->{}", s.stone_name, s.target_name))
                                        .collect::<Vec<_>>()
                                        .join(",")
                                );
                                if summary != last_printed_summary {
                                    print_prefight_plan("LIVE PRE-FIGHT DECK OPTIMIZER", &snap, &pf);
                                    last_printed_summary = summary;
                                }
                                last_prefight = Some(pf);
                            }
                        } else {
                            last_plan = None;
                            last_prefight = None;
                            if last_printed_summary != snap.room_name {
                                println!("[votv_solver] Room: {} (standby)", snap.room_name);
                                last_printed_summary = snap.room_name.clone();
                            }
                        }
                        last_state = Some(snap);
                    } else if ap.is_applying_prefight() {
                        // Keep live Deck Manager card/stone coordinates fresh while scrolling or opening Deck Manager
                        last_state = Some(snap);
                    }

                    // 4. Execute `F11` Pre-Fight Deck/Stone queue OR Battle Autoplayer when safe & game focused
                    if (ap.enabled || ap.is_applying_prefight()) && !r.is_safe_for_autoplay() {
                        ap.cancel_prefight_apply(None);
                        ap.set_enabled(false, Some("Game updated — RVAs shifted"));
                    } else if ap.is_applying_prefight() && !dragging_slider {
                        if let (Some(game_rect), Some(ref st)) = (rect, &last_state) {
                            let was_active = ap.is_applying_prefight();
                            if execute_next_prefight_step(st, game_rect, &mut ap) {
                                force_ram_poll = true;
                                if was_active && !ap.is_applying_prefight() {
                                    // Queue completed — force immediate re-solve & HUD refresh on the updated deck!
                                    last_fp = 0;
                                    last_rendered_fp = 0;
                                    println!("[votv_solver] F11: Pre-Fight suggestions applied.");
                                }
                            }
                        }
                    } else if ap.enabled && !dragging_slider {
                        if let (Some(game_rect), Some(ref st), Some(ref plan)) =
                            (rect, &last_state, &last_plan)
                        {
                            if st.in_battle {
                                if execute_next_step(r, st, last_fp, plan, game_rect, &mut ap, db) {
                                    force_ram_poll = true;
                                } else if !st.is_ready_for_player_action()
                                    && ap.last_action_at.elapsed() >= Duration::from_secs(2)
                                    && last_wait_diag_at.elapsed() >= Duration::from_secs(3)
                                {
                                    last_wait_diag_at = Instant::now();
                                    println!(
                                        "[votv_solver] Autoplay waiting: gs_type={} resolving={} queue={} ui_disabled={} grabbing={} click_to_play={}",
                                        st.game_state_type,
                                        st.game_state_resolving,
                                        st.game_state_queue_len,
                                        st.ui_disabled,
                                        st.has_card_grabbing,
                                        st.setting_click_to_play
                                    );
                                }
                            }
                        }
                    }

                    let ap_info = OverlayAutoplayInfo {
                        enabled: ap.enabled,
                        speed: ap.speed,
                        status_text: ap.status_text.clone(),
                    };
                    let ap_key = (
                        ap.enabled,
                        (ap.speed * 100.0).round() as i32,
                        ap.status_text.clone(),
                    );

                    if let Some(ref mut ov) = overlay {
                        if !ap.hud_visible {
                            ov.hide();
                        } else if fp != last_rendered_fp || rect != last_rect {
                            let status = if let Some(ref w) = r.build_warning {
                                if r.rva_mismatch {
                                    format!("⚠ {w}")
                                } else {
                                    match &last_state {
                                        Some(s) => format!("Attached · Room: {}", s.room_name),
                                        None => "Attached · Reading RAM...".into(),
                                    }
                                }
                            } else {
                                match &last_state {
                                    Some(s) => format!("Attached · Room: {}", s.room_name),
                                    None => "Attached · Reading RAM...".into(),
                                }
                            };
                            ov.update(
                                rect,
                                last_state.as_ref(),
                                last_plan.as_ref(),
                                last_prefight.as_ref(),
                                &status,
                                &ap_info,
                            );
                            last_rendered_fp = fp;
                            last_rect = rect;
                            last_ap_key = ap_key;
                        } else if ap_key != last_ap_key {
                            ov.update_autoplay_bar(&ap_info);
                            last_ap_key = ap_key;
                        }
                    }
                }
            } else if let Some(ref mut ov) = overlay {
                ov.hide();
            }
        } else {
            // Fast path between RAM polls: push any hotkey changes to the control strip right away
            let ap_key = (
                ap.enabled,
                (ap.speed * 100.0).round() as i32,
                ap.status_text.clone(),
            );
            if ap_key != last_ap_key {
                if let Some(ref mut ov) = overlay {
                    if ap.hud_visible {
                        let ap_info = OverlayAutoplayInfo {
                            enabled: ap.enabled,
                            speed: ap.speed,
                            status_text: ap.status_text.clone(),
                        };
                        ov.update_autoplay_bar(&ap_info);
                    }
                }
                last_ap_key = ap_key;
            }
        }

        thread::sleep(Duration::from_millis(25));
    }
}

fn main() {
    enable_dpi_awareness();
    let args = parse_args();
    let db = match GameDb::load_from_dir(&args.game_dir) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("[votv_solver] Failed to load GameData from {}: {e}", args.game_dir.display());
            std::process::exit(1);
        }
    };

    if args.bench {
        run_bench(&db);
        return;
    }
    if let Some(ref out) = args.preview_path {
        if let Err(e) = run_preview(
            &db,
            out,
            args.preview_multiturn,
            args.preview_prefight,
            args.speed.unwrap_or(1.0),
        ) {
            eprintln!("[votv_solver] Preview error: {e}");
            std::process::exit(1);
        }
        return;
    }
    if args.verify {
        if let Err(e) = run_verify(&args.game_dir, &db, args.launch) {
            eprintln!("[votv_solver] Verify failed: {e}");
            std::process::exit(1);
        }
        return;
    }
    if args.dump {
        if let Err(e) = run_dump(&args.game_dir, &db) {
            eprintln!("[votv_solver] Dump failed: {e}");
            std::process::exit(1);
        }
        return;
    }

    if let Err(e) = run_live_loop(&args, &db) {
        eprintln!("[votv_solver] Fatal error: {e}");
        std::process::exit(1);
    }
}
