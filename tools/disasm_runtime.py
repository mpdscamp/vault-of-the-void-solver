"""Disassemble VaultoftheVoid.exe GameMaker YYC built-in functions to extract exact .data RVAs & struct layouts."""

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


def get_reg_func_rva(data, xref_rva, secs):
    """Given the RVA of `lea rcx, [rip + str]` in Function_Add registration, find the preceding `lea rdx, [rip + func]`."""
    raw = rva_to_raw(xref_rva, secs)
    window = data[raw - 24:raw]
    pos = window.rfind(b"\x48\x8d\x15")
    if pos < 0:
        return None
    disp = struct.unpack_from("<i", window, pos + 3)[0]
    lea_rva = xref_rva - 24 + pos
    return lea_rva + 7 + disp


def disasm_rva(data, secs, label, rva, nbytes=160):
    print(f"\n=== {label} @ RVA 0x{rva:08x} ===")
    md = Cs(CS_ARCH_X86, CS_MODE_64)
    raw = rva_to_raw(rva, secs)
    if raw is None:
        print("  invalid rva")
        return []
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
            tgt = int(ins.op_str, 16)
            calls.append(tgt)
            note = f"  ; CALL 0x{tgt:08x}"
        print(f"  0x{ins.address:08x}: {ins.mnemonic:8s} {ins.op_str}{note}")
        if ins.mnemonic == "ret" and ins.address > rva + 8:
            break
    return calls


def main():
    data, secs = load_pe(EXE)
    xrefs = {
        "random_get_seed": 0x1426ecf,
        "random_set_seed": 0x1426eb2,
        "ds_list_find_value": 0x1464ecb,
        "ds_list_shuffle": 0x1464f73,
        "ds_map_find_value": 0x146522c,
        "variable_global_get": 0x14322f7,
        "instance_find": 0x143ef45,
        "room_get_name": 0x1547911,
    }
    fn_rvas = {}
    for name, xrva in xrefs.items():
        frva = get_reg_func_rva(data, xrva, secs)
        fn_rvas[name] = frva
        print(f"{name:22s} -> fn RVA = 0x{frva:08x}")

    for name in ["random_get_seed", "random_set_seed", "ds_list_find_value", "ds_list_shuffle", "ds_map_find_value", "variable_global_get", "instance_find", "room_get_name"]:
        calls = disasm_rva(data, secs, name, fn_rvas[name], 180)
        if name in ("random_get_seed", "random_set_seed", "ds_list_shuffle") and calls:
            for c in calls[:2]:
                disasm_rva(data, secs, f"  helper of {name}", c, 240)


if __name__ == "__main__":
    main()
