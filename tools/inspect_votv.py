"""Inspect Vault of the Void data.win chunks, GameData JSON schemas, and save directories."""

import json
import os
import struct
from pathlib import Path

GAME_DIR = Path(r"D:\Steam\steamapps\common\Vault of the Void")
DATA_WIN = GAME_DIR / "data.win"
GAMEDATA = GAME_DIR / "GameData"


def main():
    print("=== data.win IFF Chunks ===")
    with open(DATA_WIN, "rb") as f:
        magic, sz = struct.unpack("<4sI", f.read(8))
        print(f"Header: {magic} total_size={sz:,}")
        pos = 8
        chunks = {}
        while pos < sz + 8:
            f.seek(pos)
            hdr = f.read(8)
            if len(hdr) < 8:
                break
            cname, csz = struct.unpack("<4sI", hdr)
            name = cname.decode("latin1")
            chunks[name] = (pos, csz)
            print(f"  {name:4s} offset=0x{pos:08x} size={csz:,}")
            pos += 8 + csz

    print(f"\nVM bytecode (CODE chunk present & non-empty)? {'CODE' in chunks and chunks['CODE'][1] > 16}")

    # Check GEN8 metadata
    if "GEN8" in chunks:
        off, _ = chunks["GEN8"]
        with open(DATA_WIN, "rb") as f:
            f.seek(off + 8)
            debug, bc_ver = struct.unpack("<BB", f.read(2))
            print(f"GEN8: debug={debug} bytecode_version={bc_ver}")

    # Check GameData JSON samples
    print("\n=== GameData Schemas ===")
    for fn in sorted(GAMEDATA.glob("*.json")):
        raw = json.loads(fn.read_text(encoding="utf-8"))
        if isinstance(raw, dict):
            keys = list(raw.keys())
            first_k = keys[0] if keys else None
            sample = raw[first_k] if first_k is not None else None
            print(f"  {fn.name}: dict({len(keys)} keys), first={first_k!r} -> {str(sample)[:180]}")
        elif isinstance(raw, list):
            sample = raw[0] if raw else None
            print(f"  {fn.name}: list({len(raw)} items), first -> {str(sample)[:180]}")

    # Check LocalAppData save folders
    local = Path(os.environ.get("LOCALAPPDATA", ""))
    print("\n=== LocalAppData Vault folders ===")
    for p in local.glob("*Vault*"):
        print(" ", p)
        for sub in list(p.rglob("*"))[:20]:
            if sub.is_file():
                print(f"    {sub.relative_to(p)} ({sub.stat().st_size:,} bytes)")


if __name__ == "__main__":
    main()
