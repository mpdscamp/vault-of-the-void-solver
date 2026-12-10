"""Extract exact GML variable names accessed by Vault of the Void's compiled battle functions."""

import struct
from pathlib import Path
from capstone import Cs, CS_ARCH_X86, CS_MODE_64

EXE = Path(r"D:\Steam\steamapps\common\Vault of the Void\VaultoftheVoid.exe")


def load_pe(path: Path):
    data = path.read_bytes()
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    nsec = struct.unpack_from("<H", data, pe + 6)[0]
    opt_sz = struct.unpack_from("<H", data, pe + 20)[0]
    img_base = struct.unpack_from("<Q", data, pe + 24 + 24)[0]
    sec_off = pe + 24 + opt_sz
    secs = []
    for i in range(nsec):
        s = sec_off + i * 40
        name = data[s:s+8].rstrip(b"\x00").decode("latin1")
        vsz, va, rsz, roff = struct.unpack_from("<IIII", data, s + 8)
        secs.append((name, va, vsz, roff, rsz))
    return data, img_base, secs


def rva_to_raw(rva, secs):
    for _, va, vsz, roff, rsz in secs:
        if va <= rva < va + max(vsz, rsz):
            return roff + (rva - va)
    return None


def raw_to_rva(raw, secs):
    for _, va, vsz, roff, rsz in secs:
        if roff <= raw < roff + rsz:
            return va + (raw - roff)
    return None


def read_cstr(data, rva, secs):
    raw = rva_to_raw(rva, secs)
    if raw is None or raw < 0 or raw >= len(data):
        return ""
    e = data.find(b"\x00", raw)
    if e < 0 or e - raw > 120:
        return ""
    try:
        return data[raw:e].decode("ascii")
    except UnicodeDecodeError:
        return ""


def build_var_rva_map(data, img_base, secs):
    """Build map from .data RVA (the +8 var_id slot or +0 entry) -> variable name string!"""
    # Scan .data around 0x2010000..0x2055000 for 16-byte { ptr_to_rdata_cstr, -1 or id } entries
    var_map = {}
    _, dva, dvsz, droff, drsz = [s for s in secs if s[0] == ".data"][0]
    rdata_lo = img_base + 0x01A7A000
    rdata_hi = img_base + 0x01F4FE00
    for off in range(0, drsz - 16, 8):
        p = struct.unpack_from("<Q", data, droff + off)[0]
        if rdata_lo <= p < rdata_hi:
            nxt = struct.unpack_from("<q", data, droff + off + 8)[0]
            if nxt == -1 or (0 <= nxt <= 200000):
                s = read_cstr(data, p - img_base, secs)
                if s and len(s) >= 2 and all(c.isalnum() or c in "_@" for c in s):
                    entry_rva = dva + off
                    var_map[entry_rva] = s
                    var_map[entry_rva + 8] = s
    return var_map


def find_func_by_name(data, secs, fn_name: bytes):
    """Find a YYC compiled function by its embedded ASCII name string (referenced in its prologue)."""
    raw = data.find(fn_name + b"\x00")
    if raw < 0:
        return None
    str_rva = raw_to_rva(raw, secs)
    # Fast scan .text for 48 8d 05 <disp32> (lea rax, [rip+disp32]) referencing str_rva
    _, tva, tvsz, troff, trsz = secs[0]
    text = data[troff:troff + trsz]
    idx = 0
    while True:
        idx = text.find(b"\x48\x8d\x05", idx)
        if idx < 0:
            break
        disp = struct.unpack_from("<i", text, idx + 3)[0]
        if tva + idx + 7 + disp == str_rva:
            return tva + idx
        idx += 1
    return None


def dump_func_vars(data, secs, var_map, label, fn_rva, max_bytes=3500):
    if fn_rva is None:
        print(f"\n=== {label}: NOT FOUND ===")
        return
    md = Cs(CS_ARCH_X86, CS_MODE_64)
    raw = rva_to_raw(fn_rva, secs)
    seen = []
    seen_set = set()
    consts = []
    for ins in md.disasm(data[raw:raw + max_bytes], fn_rva):
        if "[rip" in ins.op_str:
            p = ins.op_str.split("[rip")[1].split("]")[0].replace(" ", "")
            try:
                tgt = ins.address + ins.size + int(p, 16)
                if tgt in var_map:
                    vn = var_map[tgt]
                    if vn not in seen_set and not vn.startswith("gml_Script_"):
                        seen_set.add(vn)
                        seen.append(vn)
                else:
                    s = read_cstr(data, tgt, secs)
                    if s and 2 <= len(s) <= 40 and all(32 <= ord(c) < 127 for c in s):
                        if s not in consts:
                            consts.append(s)
            except ValueError:
                pass
        if ins.mnemonic == "int3":
            break
    print(f"\n=== {label} @ 0x{fn_rva:08x} ===")
    print("  vars:", seen[:60])
    if consts:
        print("  strs:", consts[:25])


def main():
    data, img_base, secs = load_pe(EXE)
    var_map = build_var_rva_map(data, img_base, secs)
    print(f"Indexed {len(var_map)//2} static GML variable entries from .data!")

    targets = [
        b"gml_Object_obj_battle_ini_Create_0",
        b"gml_Object_obj_enemy_Create_0",
        b"gml_Object_obj_card_battle_Create_0",
        b"gml_Script_Draw",
        b"gml_Script_RigAndShuffle",
        b"gml_Script_Seed_Set_Battle",
        b"gml_Script_Damage_Enemy",
        b"gml_Script_Damage_Player",
        b"gml_Script_GameState_PlayerThreat",
        b"gml_Script_GameState_Shuffling",
        b"gml_Object_obj_spell_Create_0",
        b"gml_Object_obj_potion_Create_0",
    ]
    for t in targets:
        rva = find_func_by_name(data, secs, t)
        dump_func_vars(data, secs, var_map, t.decode(), rva, 4000)


if __name__ == "__main__":
    main()
