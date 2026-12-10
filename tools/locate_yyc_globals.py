"""Locate GameMaker YYC runtime globals (WELL512a PRNG, g_pGlobal, g_RunRoom, ds_list, ds_map) in VaultoftheVoid.exe."""

import struct
from pathlib import Path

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


def raw_to_rva(raw, secs):
    for _, va, vsz, roff, rsz in secs:
        if roff <= raw < roff + rsz:
            return va + (raw - roff)
    return None


def rva_to_raw(rva, secs):
    for _, va, vsz, roff, rsz in secs:
        if va <= rva < va + max(vsz, rsz):
            return roff + (rva - va)
    return None


def find_xrefs_to_rva(data, target_rva, secs):
    """Find x64 LEA/MOV RIP-relative references in .text to target_rva."""
    _, tva, tvsz, troff, trsz = secs[0]  # .text
    text = data[troff:troff + trsz]
    hits = []
    # Match 48 8D xx disp32 or 4C 8D xx disp32 (LEA reg, [rip + disp32])
    for i in range(len(text) - 7):
        b0, b1 = text[i], text[i + 1]
        if b0 in (0x48, 0x4C) and b1 == 0x8D:
            modrm = text[i + 2]
            if (modrm & 0xC7) == 0x05:  # RIP-relative
                disp = struct.unpack_from("<i", text, i + 3)[0]
                rip_rva = tva + i + 7
                if rip_rva + disp == target_rva:
                    hits.append(tva + i)
    return hits


def find_qword_refs(data, target_va, secs):
    """Find absolute 64-bit pointer references in .rdata/.data."""
    pat = struct.pack("<Q", target_va)
    hits = []
    start = 0
    while True:
        idx = data.find(pat, start)
        if idx < 0:
            break
        rva = raw_to_rva(idx, secs)
        if rva is not None:
            hits.append((rva, idx))
        start = idx + 1
    return hits


def main():
    data, img_base, secs = load_pe(EXE)
    print(f"ImageBase: 0x{img_base:016x}")

    funcs = [
        b"random_get_seed\x00",
        b"random_set_seed\x00",
        b"ds_list_find_value\x00",
        b"ds_list_shuffle\x00",
        b"ds_map_find_value\x00",
        b"variable_global_get\x00",
        b"variable_global_get_names\x00",
        b"instance_find\x00",
        b"room_get_name\x00",
        b"gml_Script_Seed_Set_Battle\x00",
        b"gml_Script_RigAndShuffle\x00",
    ]
    for fn in funcs:
        raw = data.find(fn)
        if raw < 0:
            print(f"{fn[:-1].decode():28s}: NOT FOUND")
            continue
        rva = raw_to_rva(raw, secs)
        va = img_base + rva
        qrefs = find_qword_refs(data, va, secs)
        xrefs = find_xrefs_to_rva(data, rva, secs)
        print(f"{fn[:-1].decode():28s}: str_rva=0x{rva:08x} qrefs={[hex(r) for r,_ in qrefs[:3]]} code_xrefs={[hex(x) for x in xrefs[:3]]}")
        # If qref is in a registration table, inspect adjacent qword (usually function pointer!)
        for qrva, qraw in qrefs[:1]:
            q0, q1, q2 = struct.unpack_from("<QQQ", data, qraw)
            print(f"    table@0x{qrva:08x}: [0]=0x{q0:x} [1]=0x{q1:x} (rva=0x{q1-img_base if q1>img_base else 0:x}) [2]=0x{q2:x}")
        # If code xref, inspect bytes around xref (usually lea rdx/rcx, str; lea r8/rdx, func; call Function_Add)
        for xrva in xrefs[:1]:
            xraw = rva_to_raw(xrva, secs)
            snippet = data[xraw - 16:xraw + 32]
            print(f"    code@0x{xrva:08x}: {snippet.hex()}")


if __name__ == "__main__":
    main()
