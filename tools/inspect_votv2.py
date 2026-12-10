"""Inspect Vault of the Void Save.sav format, EXTN extensions, and data.win script/object names."""

import json
import os
import struct
from pathlib import Path

DATA_WIN = Path(r"D:\Steam\steamapps\common\Vault of the Void\data.win")
SAVE_SAV = Path(os.environ.get("LOCALAPPDATA", "")) / "VaultoftheVoid" / "Save.sav"
GAMEDATA = Path(r"D:\Steam\steamapps\common\Vault of the Void\GameData")


def read_cstr(data: bytes, offset: int) -> str:
    end = data.find(b"\x00", offset)
    if end < 0:
        end = offset + 64
    return data[offset:end].decode("utf-8", "replace")


def main():
    # 1. Inspect Save.sav header (read-only)
    raw_sav = SAVE_SAV.read_bytes()
    print(f"=== Save.sav ({len(raw_sav)} bytes) ===")
    print("First 300 bytes:", raw_sav[:300])

    # 2. Parse data.win chunks for SCPT, OBJT, EXTN, ROOM, GLOB
    data = DATA_WIN.read_bytes()
    pos = 8
    chunks = {}
    while pos < len(data):
        cname = data[pos:pos+4].decode("latin1")
        csz = struct.unpack_from("<I", data, pos + 4)[0]
        chunks[cname] = (pos + 8, csz)
        pos += 8 + csz

    def list_chunk_names(cname: str):
        off, _ = chunks[cname]
        cnt = struct.unpack_from("<I", data, off)[0]
        ptrs = struct.unpack_from(f"<{cnt}I", data, off + 4)
        names = []
        for p in ptrs:
            str_ptr = struct.unpack_from("<I", data, p)[0]
            names.append(read_cstr(data, str_ptr))
        return names

    objs = list_chunk_names("OBJT")
    rooms = list_chunk_names("ROOM")
    scpts = list_chunk_names("SCPT")
    print(f"\n=== ROOMS ({len(rooms)}) ===")
    print(" ", rooms)

    print(f"\n=== COMBAT/DECK/RNG OBJECTS (out of {len(objs)}) ===")
    for o in objs:
        if any(k in o.lower() for k in ("battle", "combat", "deck", "hand", "card", "enemy", "player", "turn", "rng", "seed", "manager", "controller", "run", "game", "draw", "void", "spell", "potion")):
            print(" ", o)

    print(f"\n=== RNG / SHUFFLE / DRAW / SAVE SCRIPTS (out of {len(scpts)}) ===")
    for s in scpts:
        if any(k in s.lower() for k in ("seed", "rand", "shuff", "draw", "battle_start", "turn_", "save_", "combat", "threat", "purge", "intent")):
            print(" ", s)

    # Check all unique script keys used inside cards.json!
    cards = json.loads((GAMEDATA / "cards.json").read_text(encoding="utf-8"))
    op_counts = {}
    def walk_ops(node):
        if isinstance(node, list):
            for x in node: walk_ops(x)
        elif isinstance(node, dict):
            for k, v in node.items():
                if k in ("on_play", "on_pre_play", "on_post_play", "on_purge", "on_discard", "on_draw", "on_turn_end", "on_turn_start", "on_block", "on_hit", "on_kill", "on_exhaust", "on_retain", "on_void", "scripts"):
                    if isinstance(v, list):
                        for item in v:
                            if isinstance(item, dict):
                                for op in item.keys():
                                    op_counts[op] = op_counts.get(op, 0) + 1
                walk_ops(v)
    walk_ops(cards)
    print(f"\n=== cards.json unique script ops ({len(op_counts)}) — top 40 ===")
    for k, v in sorted(op_counts.items(), key=lambda x: -x[1])[:40]:
        print(f"  {k:32s}: {v}")


if __name__ == "__main__":
    main()
