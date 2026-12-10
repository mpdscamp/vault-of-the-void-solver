"""Inspect Vault of the Void combat rules, card string encoding, enemy info fields, and player struct fields."""

import json
import re
import struct
import sys
from pathlib import Path

sys.path.insert(0, r"d:\Projects\game_automations\vault_of_the_void\tools")
from disasm_structs import load_pe, EXE
from extract_battle_vars import rva_to_raw, raw_to_rva, read_cstr
from capstone import Cs, CS_ARCH_X86, CS_MODE_64

GAMEDATA = Path(r"D:\Steam\steamapps\common\Vault of the Void\GameData")
LOCALE_EN = Path(r"D:\Steam\steamapps\common\Vault of the Void\Locale\locale_en.json")


def main():
    # 1. Inspect GameData card/enemy/buff/spell/stone mechanics
    cards = json.loads((GAMEDATA / "cards.json").read_text(encoding="utf-8"))
    loc = json.loads(LOCALE_EN.read_text(encoding="utf-8"))
    print("Locale keys containing card/enemy/buff/keyword/tooltip:")
    for k in loc.keys():
        if any(w in k.lower() for w in ("card", "enem", "buff", "spell", "potion", "stone", "item", "tool", "class", "zeal", "battle", "ability")):
            v = loc[k]
            print(f"  loc[{k!r}]: {type(v).__name__} len={len(v) if hasattr(v,'__len__') else 0}")

    # Sample card names from locale
    for k in ("cards", "card_names", "card_data"):
        if k in loc:
            print(f"  sample loc[{k!r}]:", list(loc[k].items())[:4])

    # Skip Save.sav hex decode; jump straight to EXE GameState inspection
    if False:
        sav = ""
    if False:
        for line in []:
            pass

    # 2. Scan VaultoftheVoid.exe for struct/var names in Card_SetUp, GameState_EnemyTurn, Enemy_* scripts
    data, secs = load_pe(EXE)
    var_map = {}
    r0 = rva_to_raw(0x0202A000, secs)
    for off in range(0, 0x2A000, 16):
        p, vid = struct.unpack_from("<QQ", data, r0 + off)
        if 0x141A7A000 <= p < 0x141F4FE00:
            s = read_cstr(data, p - 0x140000000, secs)
            if s and len(s) >= 2 and all(c.isalnum() or c == "_" for c in s):
                var_map[0x0202A000 + off + 8] = s

    rdata_raw = rva_to_raw(0x01A7A000, secs)
    rdata = data[rdata_raw:rdata_raw + 0x4D5000]
    gs_fns = sorted(set(m.group(0).decode() for m in re.finditer(rb"gml_Script_GameState_[A-Za-z0-9_]+", rdata)))
    print(f"\nAll GameState_* scripts ({len(gs_fns)}):", gs_fns[:35])

    _, tva, _, troff, trsz = secs[0]
    text = data[troff:troff + trsz]
    md = Cs(CS_ARCH_X86, CS_MODE_64)

    def find_fn(name_bytes):
        raw = data.find(name_bytes + b"\x00")
        if raw < 0:
            return None
        srva = raw_to_rva(raw, secs)
        for modrm in (0x05, 0x0D, 0x15, 0x1D, 0x25, 0x2D, 0x35, 0x3D):
            pat = bytes([0x48, 0x8D, modrm])
            idx = 0
            while True:
                idx = text.find(pat, idx)
                if idx < 0:
                    break
                if tva + idx + 7 + struct.unpack_from("<i", text, idx + 3)[0] == srva:
                    return tva + idx
                idx += 1
        return None

    for fn in [
        b"gml_Script_Card_SetUp",
        b"gml_Script_GameState_PlayerTurnStart",
        b"gml_Script_GameState_PlayerTurnEnd",
        b"gml_Script_GameState_EnemyTurn",
        b"gml_Script_GameState_EnemyAbility",
        b"gml_Script_GameState_BattleStart",
    ]:
        rva = find_fn(fn)
        if not rva:
            continue
        raw = rva_to_raw(rva, secs)
        vs = []
        for ins in md.disasm(data[raw:raw + 7000], rva):
            if "[rip" in ins.op_str:
                part = ins.op_str.split("[rip")[1].split("]")[0].replace(" ", "")
                try:
                    tgt = ins.address + ins.size + int(part, 16)
                    if tgt in var_map and var_map[tgt] not in vs and not var_map[tgt].startswith(("gml_", "___")):
                        vs.append(var_map[tgt])
                except ValueError:
                    pass
            if ins.mnemonic == "int3":
                break
        print(f"\n=== {fn.decode()} ({len(vs)} vars) ===")
        print(" ", vs[:45])


if __name__ == "__main__":
    main()
