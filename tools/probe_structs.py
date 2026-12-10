"""Verify live RefDynamicArray, CMap, and CInstance x/y/object_index offsets in VaultoftheVoid.exe."""

import struct
import sys

sys.path.insert(0, r"d:\Projects\game_automations\vault_of_the_void\tools")
from live_mem_probe import MemReader, find_votv_pid, load_data_win_names, RVA_GLOBAL_OBJ, RVA_MAP_ARRAY


def main():
    rooms, objs = load_data_win_names()
    pid = find_votv_pid()
    mr = MemReader(pid)
    vnames = mr.read_var_names()
    g_ptr = mr.u64(mr.base + RVA_GLOBAL_OBJ)
    gvars = mr.read_yyobj_vars(g_ptr, vnames)

    # 1. RefDynamicArray layout on global.GAMESTATENAMES
    gs_str = gvars["GAMESTATENAMES"]
    gs_addr = int(gs_str.split("@0x")[1][:-1], 16)
    print(f"GAMESTATENAMES RefDynamicArray @ 0x{gs_addr:x}:")
    hdr = mr.read(gs_addr, 0x90)
    for off in range(0, 0x90, 8):
        q = struct.unpack_from("<Q", hdr, off)[0]
        i0, i1 = struct.unpack_from("<II", hdr, off)
        print(f"  +0x{off:02x}: u64=0x{q:016x} (u32={i0}, {i1})")
        if q > 0x10000 and off >= 0x40:
            sample = mr.read(q, 48)
            vals = [mr.decode_rvalue(sample[i * 16:(i + 1) * 16]) for i in range(3)]
            if any(isinstance(v, str) and not v.startswith("<") for v in vals):
                print(f"     ---> DEREF(+0x{off:02x}) RValues: {vals}")

    # 2. CInstance x/y/object_index
    print("\nCInstance layout check:")
    for p in mr.walk_instances()[21:24]:
        raw = mr.read(p, 0x1B0)
        iv = mr.read_yyobj_vars(p, vnames)
        cid = struct.unpack_from("<i", raw, 0xBC)[0]
        print(f"  Inst@0x{p:x} id={cid} text_x={iv.get('text_x')} text_y={iv.get('text_y')}")
        for off in range(0x80, 0x180, 4):
            f = struct.unpack_from("<f", raw, off)[0]
            i = struct.unpack_from("<i", raw, off)[0]
            if 10.0 <= f <= 1920.0 and abs(f - round(f)) < 0.05:
                print(f"    f32@+0x{off:03x} = {f:.2f}")
            if 0 < i < len(objs) and off in (0xA8, 0xAC, 0xB0, 0xB4, 0xB8, 0xC0, 0xC4, 0xC8, 0xCC, 0xD0):
                print(f"    i32@+0x{off:03x} = {i} ({objs[i]})")

    # 3. CMap (MOBGROUPS id=22)
    m_arr = mr.u64(mr.base + RVA_MAP_ARRAY)
    cmap = mr.u64(m_arr + 22 * 8)
    tbl = mr.u64(cmap)
    buckets = mr.u64(tbl)
    mask = mr.u32(tbl + 8)
    print(f"\nCMap[22] @ 0x{cmap:x} tbl=0x{tbl:x} buckets=0x{buckets:x} mask=0x{mask:x}")
    found = 0
    for b in range(mask + 1):
        node = mr.u64(buckets + b * 16)
        while node and node > 0x10000 and found < 5:
            kptr = mr.u64(node + 0x18)
            vptr = mr.u64(node + 0x20)
            k_rv = mr.decode_rvalue(mr.read(kptr, 16))
            v_rv = mr.decode_rvalue(mr.read(vptr, 16))
            v2_rv = mr.decode_rvalue(mr.read(kptr + 0x10, 16)) if kptr > 0x10000 else None
            print(f"  node@0x{node:x}: key={k_rv!r} val(+0x20)={v_rv!r} val(k+0x10)={v2_rv!r}")
            found += 1
            node = mr.u64(node + 8)

    mr.close()


if __name__ == "__main__":
    main()
