"""Disassemble the exact inner GameMaker YYC helpers for PRNG, g_pGlobal, GMLVar2Name, CInstance, ds_list, ds_map, and Room."""

import struct
from pathlib import Path
from capstone import Cs, CS_ARCH_X86, CS_MODE_64

EXE = Path(r"D:\Steam\steamapps\common\Vault of the Void\VaultoftheVoid.exe")


def load_pe(path: Path):
    data = path.read_bytes()
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    nsec = struct.unpack_from("<H", data, pe + 6)[0]
    opt_sz = struct.unpack_from("<H", data, pe + 20)[0]
    sec_off = pe + 24 + opt_sz
    secs = []
    for i in range(nsec):
        s = sec_off + i * 40
        name = data[s:s+8].rstrip(b"\x00").decode("latin1")
        vsz, va, rsz, roff = struct.unpack_from("<IIII", data, s + 8)
        secs.append((name, va, vsz, roff, rsz))
    return data, secs


def rva_to_raw(rva, secs):
    for _, va, vsz, roff, rsz in secs:
        if va <= rva < va + max(vsz, rsz):
            return roff + (rva - va)
    return None


def disasm(data, secs, label, rva, nbytes=220):
    print(f"\n=== {label} @ RVA 0x{rva:08x} ===")
    md = Cs(CS_ARCH_X86, CS_MODE_64)
    raw = rva_to_raw(rva, secs)
    for ins in md.disasm(data[raw:raw + nbytes], rva):
        note = ""
        if "[rip" in ins.op_str:
            p = ins.op_str.split("[rip")[1].split("]")[0].replace(" ", "")
            try:
                tgt = ins.address + ins.size + int(p, 16)
                note = f"  ; -> RVA 0x{tgt:08x}"
            except ValueError:
                pass
        print(f"  0x{ins.address:08x}: {ins.mnemonic:8s} {ins.op_str}{note}")
        if ins.mnemonic == "ret" and ins.address > rva + 6:
            break


def main():
    data, secs = load_pe(EXE)
    targets = [
        ("WELL512_SetSeed", 0x01548990, 180),
        ("ds_list_find_value", 0x0145f990, 160),
        ("ds_list_shuffle", 0x01460300, 180),
        ("ds_map_find_value", 0x01461730, 160),
        ("YYObjectBase_GetVar", 0x01413bb0, 220),
        ("GMLVar_FindName", 0x01473c00, 160),
        ("Room_GetCurrentId", 0x0154a9e0, 80),
        ("CInstanceIter_Init", 0x0146e660, 220),
    ]
    for label, rva, n in targets:
        disasm(data, secs, label, rva, n)


if __name__ == "__main__":
    main()
