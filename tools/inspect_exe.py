"""Inspect VaultoftheVoid.exe PE headers, exports, strings, and data.win EXTN/GLOB/STRG anchors."""

import struct
from pathlib import Path

EXE = Path(r"D:\Steam\steamapps\common\Vault of the Void\VaultoftheVoid.exe")
DATA_WIN = Path(r"D:\Steam\steamapps\common\Vault of the Void\data.win")


def read_cstr(data: bytes, offset: int) -> str:
    end = data.find(b"\x00", offset)
    return data[offset:end].decode("utf-8", "replace") if end > offset else ""


def main():
    exe = EXE.read_bytes()
    pe_off = struct.unpack_from("<I", exe, 0x3C)[0]
    sig = exe[pe_off:pe_off+4]
    mach, nsec = struct.unpack_from("<HH", exe, pe_off + 4)
    opt_sz = struct.unpack_from("<H", exe, pe_off + 20)[0]
    magic = struct.unpack_from("<H", exe, pe_off + 24)[0]
    print(f"PE: sig={sig} machine=0x{mach:x} sections={nsec} opt_magic=0x{magic:x} (0x20b=PE64)")

    sec_off = pe_off + 24 + opt_sz
    sections = []
    for i in range(nsec):
        s = sec_off + i * 40
        name = exe[s:s+8].rstrip(b"\x00").decode("latin1")
        vsize, vaddr, rsz, roff = struct.unpack_from("<IIII", exe, s + 8)
        sections.append((name, vaddr, vsize, roff, rsz))
        print(f"  Section {name:8s} va=0x{vaddr:08x} vsz=0x{vsize:08x} raw=0x{roff:08x} rsz=0x{rsz:08x}")

    # Search for key GameMaker YYC runtime strings in exe!
    print("\n=== Key YYC runtime string anchors in VaultoftheVoid.exe ===")
    for kw in [
        b"random_get_seed",
        b"random_set_seed",
        b"ds_list_find_value",
        b"ds_list_shuffle",
        b"ds_map_find_value",
        b"YYExtensionInitialise",
        b"gml_Script_Seed_Set_Battle",
        b"gml_Script_RigAndShuffle",
        b"gml_Object_obj_enemy",
        b"gml_Object_obj_card_battle",
        b"obj_controller",
        b"deck_list",
        b"hand_list",
        b"draw_pile",
    ]:
        cnt = exe.count(kw)
        pos = exe.find(kw)
        print(f"  {kw.decode():30s}: count={cnt:3d} first_raw=0x{pos:08x}" if pos >= 0 else f"  {kw.decode():30s}: NOT FOUND")

    # Inspect EXTN chunk in data.win
    dw = DATA_WIN.read_bytes()
    pos = 8
    chunks = {}
    while pos < len(dw):
        cname = dw[pos:pos+4].decode("latin1")
        csz = struct.unpack_from("<I", dw, pos + 4)[0]
        chunks[cname] = (pos + 8, csz)
        pos += 8 + csz

    off, sz = chunks["EXTN"]
    cnt = struct.unpack_from("<I", dw, off)[0]
    ptrs = struct.unpack_from(f"<{cnt}I", dw, off + 4)
    print(f"\n=== EXTN extensions ({cnt}) ===")
    for p in ptrs:
        s1, s2, s3 = struct.unpack_from("<III", dw, p)
        print(f"  ext: {read_cstr(dw, s1)!r} | {read_cstr(dw, s2)!r} | {read_cstr(dw, s3)!r}")

    # Inspect battle-related strings in data.win STRG to see exact variable names!
    off, sz = chunks["STRG"]
    cnt = struct.unpack_from("<I", dw, off)[0]
    ptrs = struct.unpack_from(f"<{cnt}I", dw, off + 4)
    all_strs = [read_cstr(dw, p + 4) for p in ptrs]
    print(f"\n=== Interesting variable-like strings in STRG (total {cnt}) ===")
    var_hits = [s for s in all_strs if 3 <= len(s) <= 32 and s.replace("_", "").isalnum() and any(k in s.lower() for k in ("deck", "hand", "discard", "threat", "energy", "block", "intent", "draw", "seed", "purge", "enemy_list", "enemies", "battle"))]
    print(" ", sorted(set(var_hits))[:80])


if __name__ == "__main__":
    main()
