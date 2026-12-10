# Vault of the Void — Clairvoyant Fight Solver & Autoplayer

Read-only, non-intrusive battle solver, gothic-void overlay, and safe Win32 `SendInput` autoplayer for **Vault of the Void** (64-bit Windows Steam build).

- **Zero game files modified, zero DLL injection**: reads live GameMaker YYC memory via `ReadProcessMemory` (`PROCESS_VM_READ`), including the exact ordered draw pile (`deck`) and live `WELL512a` PRNG state (`array_shuffle_ext`).
- **Full GameData coverage**: dynamically compiles all 10 `GameData/*.json` tables — all **5 classes**, **596 cards**, **506 relics/items**, **163 buffs**, **51 spells**, **14 potions**, **28 void stones**, **46 zeals**, **115 enemies** (`70/70` enemy passives), **290 enemy abilities**, and **50 challenge coins** + in-battle Impossible+ Instability modifiers (`011`, `012`, `019`, `022`).
- **Pre-Fight Deck, Backpack & Void Stone Optimizer (`F11` Auto-Apply)**: automatically reads the upcoming encounter on Pre-Fight (`rm_prefight`) and stays live-linked while you swap cards in Deck Manager (`rm_deckmanager`), running CRN 2-turn `SimFight` Monte-Carlo evaluation + enemy passive danger analysis to recommend exact Backpack ↔ Deck swaps and Void Stone sockets. Press **`F11`** anytime on Pre-Fight or Deck Manager to automatically open Deck Manager (if needed), scroll, drag the swaps, and socket the loose Void Stones via `SendInput`.
- **In-game Autoplayer, Speed Slider (`0.25x`–`5.00x`) & Live HUD Toggle (`F10`)**: click **AUTO ON/OFF** or drag the Speed Slider right inside the top-right HUD without stealing focus from Vault of the Void, or press `F10` anytime to show/hide the overlay. Your chosen speed persists automatically in `solver_settings.json`.

---

## Quick Start

### Option A — Automatic Launch via Steam (Recommended)
In **Steam → Vault of the Void → Properties → General → Launch Options**, paste:

```text
"<path-to-repo>\steam_launch.cmd" %command%
```

The solver starts automatically with Vault of the Void (`--exit-with-game --hide-console`) and closes cleanly when you exit the game. Autoplay always starts **OFF** by default until you toggle it on.

### Option B — PowerShell Launcher

```powershell
# Start overlay + solver (launches game if not running)
.\launch_solver.ps1 -Launch

# Start with Autoplayer enabled at 2.0x speed
.\launch_solver.ps1 -Launch -Autoplay -Speed 2.0

# Verify live read-only attach & PE/RVA build match
.\launch_solver.ps1 -Verify

# Run offline Turn-0 Lethal & Multi-Turn benchmarks
.\launch_solver.ps1 -Bench
```

### Option C — Direct CLI (`solver\target\release\votv_solver.exe`)

| Flag | Description |
| :--- | :--- |
| `--launch` | Launch `VaultoftheVoid.exe` if not already running |
| `--autoplay` | Start with Battle Autoplayer enabled (default: `OFF`) |
| `--speed <0.25..5.0>` | Override saved speed multiplier (default: `solver_settings.json` or `1.0`) |
| `--exit-with-game` | Exit automatically when `VaultoftheVoid.exe` closes |
| `--hide-console` | Detach console window (used by `steam_launch.cmd`) |
| `--no-overlay` | Console-only mode (no Win32 overlay) |
| `--verify` | Attach read-only, check PE build + `WELL512a` + globals, and exit |
| `--dump` | Dump live battle state and optimal plan as JSON, then exit |
| `--bench` | Run Turn-0 Lethal, Multi-Turn Clairvoyant, and Pre-Fight Optimizer benchmarks |
| `--preview <out.bmp>` | Render 1920×1080 overlay preview BMP (Turn-0 Lethal) |
| `--preview-multiturn <out.bmp>` | Render 1920×1080 overlay preview BMP (Multi-Turn Clairvoyant) |
| `--preview-prefight <out.bmp>` | Render 1920×1080 overlay preview BMP (Pre-Fight Deck & Backpack Optimizer) |
| `--game-dir <path>` | Override Vault of the Void install directory |

---

## In-Game Controls & Safety

| Control | Action |
| :--- | :--- |
| **HUD `AUTO ON/OFF` button** | Toggle Battle Autoplayer ON/OFF (non-activating — game keeps focus) |
| **HUD Speed Slider** | Drag smoothly from `0.25x` to `5.00x` (auto-saved on release) |
| `F8` | Toggle Battle Autoplayer ON/OFF |
| `F6` / `F7` | Decrease / Increase Autoplayer speed (auto-saved) |
| `F10` | **Show / Hide HUD Overlay live** (auto-hides on Alt-Tab too; solver & hotkeys keep working) |
| `F11` | **Auto-Apply Pre-Fight Suggestions** — opens Deck Manager (if on Pre-Fight) and drags recommended Backpack ↔ Deck swaps & Void Stone sockets (press `F11` again or `Esc` to cancel) |
| `Esc` or `F9` | **Emergency Stop** — immediately aborts mid-drag (battle or pre-fight) and releases mouse buttons |

Built-in safety guards:
- Pauses automatically if the game loses focus (Alt-Tab), while you hold LMB, or while you drag the Speed Slider.
- Executes only **Step #1** when `GameState_PlayerBattle` (`0`) is idle (`resolving == false`, empty state queues), then re-reads RAM and re-solves every action.
- Handles interactive mid-battle prompts (`12=CardDiscard`, `17=CardSelect` with viewport scrolling, `22=Pet_Weave`, `23=Pet_Select` with Proceed button).
- Auto-pauses if 3 consecutive attempts leave battle state unchanged.
- Checks the live `VaultoftheVoid.exe` PE header (`TimeDateStamp` / `SizeOfImage`) and validates globals on attach; if a future Steam patch shifts memory RVAs, Autoplay is automatically disabled with an HUD warning.

---

## Building & Testing

```powershell
Set-Location solver
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

### Project Layout
- [solver/src/gamedata.rs](solver/src/gamedata.rs) — Compiler for all 10 `GameData/*.json` tables and `Locale/locale_en.json`
- [solver/src/rng.rs](solver/src/rng.rs) — Exact GameMaker `WELL512a` + `Seed_Set_Battle` + `RigAndShuffle`
- [solver/src/mem.rs](solver/src/mem.rs) — Read-only Win32 RAM reader & PE/RVA safety guard
- [solver/src/engine.rs](solver/src/engine.rs) — Multi-turn clairvoyant beam-search fight solver & CRN pre-fight evaluator
- [solver/src/prefight.rs](solver/src/prefight.rs) — Pre-Fight Deck, Backpack & Void Stone matchup optimizer
- [solver/src/autoplay.rs](solver/src/autoplay.rs) — Win32 `SendInput` battle autoplayer, `F8`/`F6`/`F7`/`F10`/`Esc` hotkeys, and speed persistence
- [solver/src/overlay.rs](solver/src/overlay.rs) — Native Win32 per-pixel alpha gothic-void HUD & interactive Speed Slider
- [solver/src/main.rs](solver/src/main.rs) — CLI, live loop, verification, and preview modes
- [tools/](tools/) — Offline PE/memory inspection scripts for re-verifying RVAs after future Steam updates
