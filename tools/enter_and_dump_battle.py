"""Click into an active Vault of the Void fight (read-only on Save.sav) and dump all live battle structs."""

import ctypes
import ctypes.wintypes as wt
import json
import struct
import sys
import time

sys.path.insert(0, r"d:\Projects\game_automations\vault_of_the_void\tools")
from live_mem_probe import (
    MemReader,
    find_votv_pid,
    load_data_win_names,
    RVA_CURRENT_ROOM,
    RVA_GLOBAL_OBJ,
    RVA_RANDOM_SEED,
    RVA_WELL_INDEX,
    RVA_WELL_STATE,
)
from inspect_battle_live import dump_struct, read_array, read_ds_map

import subprocess

user32 = ctypes.WinDLL("user32", use_last_error=True)
user32.GetClientRect.argtypes = [wt.HWND, ctypes.POINTER(wt.RECT)]
user32.ClientToScreen.argtypes = [wt.HWND, ctypes.POINTER(wt.POINT)]
user32.SetForegroundWindow.argtypes = [wt.HWND]
user32.ShowWindow.argtypes = [wt.HWND, ctypes.c_int]


def find_hwnd_for_pid(target_pid: int) -> int:
    out = subprocess.check_output(
        ["powershell", "-Command", f"(Get-Process -Id {target_pid} -ErrorAction SilentlyContinue).MainWindowHandle"],
        text=True,
    ).strip()
    return int(out) if out.isdigit() else 0


def click_game_xy(hwnd: int, gx: float, gy: float, gw: float = 1920.0, gh: float = 1080.0):
    """Click at GameMaker GUI coordinates (gx, gy) inside hwnd using Win32."""
    user32.ShowWindow(hwnd, 9)  # SW_RESTORE
    user32.SetForegroundWindow(hwnd)
    time.sleep(0.12)
    r = wt.RECT()
    user32.GetClientRect(hwnd, ctypes.byref(r))
    pt = wt.POINT(int(gx / gw * r.right), int(gy / gh * r.bottom))
    user32.ClientToScreen(hwnd, ctypes.byref(pt))
    user32.SetCursorPos(pt.x, pt.y)
    time.sleep(0.12)
    user32.mouse_event(0x0002, 0, 0, 0, 0)
    time.sleep(0.06)
    user32.mouse_event(0x0004, 0, 0, 0, 0)


def main():
    rooms, objs = load_data_win_names()
    pid = find_votv_pid()
    hwnd = find_hwnd_for_pid(pid)
    print(f"PID={pid} HWND=0x{hwnd:x}", flush=True)
    mr = MemReader(pid)
    vnames = mr.read_var_names()

    for step in range(12):
        # Check current live objects
        insts = []
        for p in mr.walk_instances():
            if mr.u32(p + 0xB8) & 0x100003:
                continue
            oid = mr.i32(p + 0xC0)
            oname = objs[oid] if 0 <= oid < len(objs) else f"obj#{oid}"
            x, y = struct.unpack("<ff", mr.read(p + 0xF4, 8))
            insts.append((p, oid, oname, x, y))

        names_set = {x[2] for x in insts}
        print(f"\n[step {step}] objects: {sorted(names_set)[:20]}", flush=True)

        if "obj_battle_ini" in names_set or "obj_enemy" in names_set or "obj_card_battle" in names_set:
            print("IN BATTLE! Waiting 1.5s for cards/enemies to finish dealing...", flush=True)
            time.sleep(1.5)
            break

        # 1) On main menu, click Continuar (alignment=4 means right-aligned, so click x - 90!)
        if "obj_mainmenu_ini" in names_set:
            for p, _, oname, x, y in insts:
                if oname == "obj_menubutton":
                    iv = mr.read_yyobj_vars(p, vnames)
                    if str(iv.get("buttonString", "")).lower() in ("continuar", "continue"):
                        print(f"  -> Clicking Continuar at ({x - 90:.0f}, {y:.0f})", flush=True)
                        click_game_xy(hwnd, x - 90, y)
                        time.sleep(2.0)
                        break
            continue

        # 3) On prefight screen, click Fight / Start button
        if "obj_prefight_ini" in names_set or any("prefight" in n for n in names_set):
            for p, _, oname, x, y in insts:
                if "button" in oname.lower():
                    iv = mr.read_yyobj_vars(p, vnames)
                    bs = str(iv.get("buttonString", ""))
                    print(f"  prefight button {oname} ({bs!r}) at ({x:.0f},{y:.0f})", flush=True)
            # Click rightmost/bottom-right button (usually Fight!)
            btns = [it for it in insts if "button" in it[2].lower() and it[3] > 1200 and it[4] > 700]
            if btns:
                _, _, bn, bx, by = btns[0]
                print(f"  -> Clicking prefight fight button {bn} at ({bx:.0f},{by:.0f})", flush=True)
                click_game_xy(hwnd, bx, by)
                time.sleep(2.0)
                continue

        # 4) On hexmap, find clickable enemy tile!
        hex_tiles = [it for it in insts if "hex" in it[2].lower() or "tile" in it[2].lower() or "mob" in it[2].lower()]
        for p, _, oname, x, y in hex_tiles[:15]:
            iv = mr.read_yyobj_vars(p, vnames)
            interesting = {k: iv[k] for k in iv if any(w in k.lower() for w in ("type", "mob", "open", "avail", "clear", "click", "state", "adj", "room", "loc"))}
            if interesting:
                print(f"  hex {oname} ({x:.0f},{y:.0f}): {str(interesting)[:160]}", flush=True)
        # Try clicking an available enemy tile if found
        clicked_hex = False
        for p, _, oname, x, y in hex_tiles:
            iv = mr.read_yyobj_vars(p, vnames)
            if (iv.get("available") or iv.get("clickable") or iv.get("can_click") or iv.get("open")) and not iv.get("cleared"):
                print(f"  -> Clicking hex {oname} at ({x:.0f},{y:.0f})", flush=True)
                click_game_xy(hwnd, x, y)
                clicked_hex = True
                time.sleep(1.5)
                break
        if not clicked_hex:
            time.sleep(1.0)

    # Dump full battle snapshot!
    g_ptr = mr.u64(mr.base + RVA_GLOBAL_OBJ)
    gvars = mr.read_yyobj_vars(g_ptr, vnames)
    pr = gvars.get("PLAYERRUN")
    out = {
        "well512": {
            "seed": mr.u32(mr.base + RVA_RANDOM_SEED),
            "index": mr.u32(mr.base + RVA_WELL_INDEX),
            "state": list(struct.unpack("<16I", mr.read(mr.base + RVA_WELL_STATE, 64))),
        },
        "PLAYERRUN": None,
        "battle_objects": [],
    }
    if isinstance(pr, str) and pr.startswith("<Struct@0x"):
        pr_addr = int(pr.split("@0x")[1][:-1], 16)
        out["PLAYERRUN"] = dump_struct(mr, pr_addr, vnames, depth=2)

    for p in mr.walk_instances():
        if mr.u32(p + 0xB8) & 0x100003:
            continue
        oid = mr.i32(p + 0xC0)
        oname = objs[oid] if 0 <= oid < len(objs) else f"obj#{oid}"
        if any(w in oname.lower() for w in ("battle", "enemy", "card", "spell", "potion", "player", "threat", "void", "endturn", "pile", "buff", "deck")):
            x, y = struct.unpack("<ff", mr.read(p + 0xF4, 8))
            out["battle_objects"].append({
                "obj": oname,
                "id": mr.i32(p + 0xBC),
                "x": round(x, 1),
                "y": round(y, 1),
                "vars": dump_struct(mr, p, vnames, depth=1),
            })

    dump_path = r"d:\Projects\game_automations\vault_of_the_void\tools\live_battle_dump.json"
    with open(dump_path, "w", encoding="utf-8") as f:
        json.dump(out, f, indent=2, default=str)
    print(f"\nSaved full live battle dump ({len(out['battle_objects'])} battle objects) -> {dump_path}", flush=True)
    mr.close()


if __name__ == "__main__":
    main()
