"""Extract exact struct layouts for CList, CList::Shuffle (WELL512a), CMap, YYObjectBase, VarNameMap, and CInstance."""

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
    calls = []
    for ins in md.disasm(data[raw:raw + nbytes], rva):
        note = ""
        if "[rip" in ins.op_str:
            p = ins.op_str.split("[rip")[1].split("]")[0].replace(" ", "")
            try:
                tgt = ins.address + ins.size + int(p, 16)
                note = f"  ; -> RVA 0x{tgt:08x}"
            except ValueError:
                pass
        if ins.mnemonic == "call" and ins.op_str.startswith("0x"):
            calls.append(int(ins.op_str, 16))
        print(f"  0x{ins.address:08x}: {ins.mnemonic:8s} {ins.op_str}{note}")
        if ins.mnemonic == "ret" and ins.address > rva + 6:
            break
    return calls


def main():
    data, secs = load_pe(EXE)
    disasm(data, secs, "CList_FindValue", 0x0140d210, 80)
    disasm(data, secs, "CList_Size", 0x014119f0, 40)
    sh_calls = disasm(data, secs, "CList_Shuffle", 0x01411910, 220)
    for c in sh_calls[:2]:
        disasm(data, secs, f"  Shuffle_Helper 0x{c:x}", c, 240)
    disasm(data, secs, "CMap_FindValue", 0x0140c760, 140)
    disasm(data, secs, "YYObjectBase_FindSlot", 0x013e6f20, 140)
    disasm(data, secs, "VarNameMap_Find", 0x01473e50, 140)
    disasm(data, secs, "CInstanceIter_Next", 0x0146e8a0, 180)
    # Also find g_RunRoom by checking CInstanceIter_Init continuation at 0x0146e6ac
    disasm(data, secs, "CInstanceIter_Init_Cont", 0x0146e6ac, 260)


if __name__ == "__main__":
    main()
