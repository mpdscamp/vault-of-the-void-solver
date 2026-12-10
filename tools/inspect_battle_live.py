"""Inspect live VaultoftheVoid.exe screen objects, structs, and battle state via read-only ReadProcessMemory."""

import ctypes
import ctypes.wintypes as wt
import json
import struct
import sys
import time

sys.path.insert(0, r"d:\Projects\game_automations\vault_of_the_void\tools")
from live_mem_probe import (
    MemReader,
    find_votv_pid,
    load_data_win_names,
    RVA_CURRENT_ROOM,
    RVA_GLOBAL_OBJ,
    RVA_LIST_ARRAY,
    RVA_LIST_COUNT,
    RVA_MAP_ARRAY,
    RVA_RANDOM_SEED,
    RVA_WELL_INDEX,
    RVA_WELL_STATE,
)


def read_array(mr: MemReader, addr: int, max_len: int = 100):
    if addr < 0x10000:
        return []
    p_data = mr.u64(addr + 0x08)
    length = mr.u32(addr + 0x24)
    if not p_data or length == 0 or length > 50000:
        return []
    n = min(length, max_len)
    raw = mr.read(p_data, n * 16)
    return [mr.decode_rvalue(raw[i * 16:(i + 1) * 16]) for i in range(len(raw) // 16)]


def read_ds_map(mr: MemReader, map_id: int, max_items: int = 80):
    m_arr = mr.u64(mr.base + RVA_MAP_ARRAY)
    if not m_arr or map_id < 0 or map_id > 50000:
        return {}
    cmap = mr.u64(m_arr + map_id * 8)
    if not cmap or cmap < 0x10000:
        return {}
    tbl = mr.u64(cmap)
    if not tbl or tbl < 0x10000:
        return {}
    buckets = mr.u64(tbl)
    mask = mr.u32(tbl + 8)
    if not buckets or mask > 65536:
        return {}
    out = {}
    for b in range(mask + 1):
        node = mr.u64(buckets + b * 16)
        while node and node > 0x10000 and len(out) < max_items:
            kv = mr.u64(node + 0x18)
            if kv > 0x10000:
                k = mr.decode_rvalue(mr.read(kv, 16))
                v = mr.decode_rvalue(mr.read(kv + 0x10, 16))
                out[str(k)] = v
            node = mr.u64(node + 8)
    return out


def dump_struct(mr: MemReader, addr: int, vnames: dict[int, str], depth: int = 1):
    if addr < 0x10000:
        return {}
    vs = mr.read_yyobj_vars(addr, vnames)
    out = {}
    for k, v in vs.items():
        if isinstance(v, str) and v.startswith("<Kind(15)=0x"):
            raw = int(v.split("=0x")[1][:-1], 16)
            tag = raw >> 32
            hid = raw & 0xFFFFFFFF
            if tag == 0x2000001:
                out[k] = {"ds_list": hid, "items": mr.read_ds_list(hid)[:20]}
            elif tag == 0x2000002:
                out[k] = {"ds_map": hid, "items": read_ds_map(mr, hid, 20)}
            else:
                out[k] = v
        elif isinstance(v, str) and v.startswith("<Array@0x"):
            a = int(v.split("@0x")[1][:-1], 16)
            out[k] = read_array(mr, a, 25)
        elif isinstance(v, str) and v.startswith("<Struct@0x") and depth > 0:
            a = int(v.split("@0x")[1][:-1], 16)
            # Only recurse into data structs (m_kind == 1 or 5), not method closures (m_kind == 3)
            mkind = mr.u32(a + 0x7C)
            if mkind != 3:
                out[k] = dump_struct(mr, a, vnames, depth - 1)
            else:
                out[k] = "<method>"
        else:
            out[k] = v
    return out


def main():
    rooms, objs = load_data_win_names()
    pid = find_votv_pid()
    if not pid:
        print("VaultoftheVoid.exe is not running!")
        return
    mr = MemReader(pid)
    vnames = mr.read_var_names()
    room_id = mr.i32(mr.base + RVA_CURRENT_ROOM)
    room_name = rooms[room_id] if 0 <= room_id < len(rooms) else f"#{room_id}"
    print(f"PID={pid} Room={room_id} ({room_name})")

    seed = mr.u32(mr.base + RVA_RANDOM_SEED)
    widx = mr.u32(mr.base + RVA_WELL_INDEX)
    wstate = struct.unpack("<16I", mr.read(mr.base + RVA_WELL_STATE, 64))
    print(f"WELL512a: seed={seed} idx={widx} s[0..3]={wstate[:4]}")

    g_ptr = mr.u64(mr.base + RVA_GLOBAL_OBJ)
    gvars = mr.read_yyobj_vars(g_ptr, vnames)
    pr = gvars.get("PLAYERRUN")
    print(f"global.PLAYERRUN = {pr!r}")
    if isinstance(pr, str) and pr.startswith("<Struct@0x"):
        pr_addr = int(pr.split("@0x")[1][:-1], 16)
        pr_dump = dump_struct(mr, pr_addr, vnames, depth=1)
        print("PLAYERRUN keys:", sorted(pr_dump.keys()))
        for k in sorted(pr_dump.keys()):
            val_s = json.dumps(pr_dump[k], default=str)
            print(f"  PLAYERRUN.{k} = {val_s[:180]}")

    print("\n=== Live Room Instances ===")
    for p in mr.walk_instances():
        flags = mr.u32(p + 0xB8)
        if flags & 0x100003:
            continue
        oid = mr.i32(p + 0xC0)
        oname = objs[oid] if 0 <= oid < len(objs) else f"obj#{oid}"
        x, y = struct.unpack("<ff", mr.read(p + 0xF4, 8))
        if oname in ("obj_particles", "obj_particles_high", "obj_particles_mid", "obj_particles_low"):
            continue
        iv = mr.read_yyobj_vars(p, vnames)
        interesting = any(w in oname.lower() for w in ("battle", "enemy", "card", "menu", "hex", "button", "spell", "potion", "player", "threat", "deck", "void", "prefight"))
        if interesting or room_name == "rm_battle":
            summary = {k: iv[k] for k in sorted(iv.keys()) if not (isinstance(iv[k], str) and iv[k].startswith("<Struct@"))}
            print(f"  {oname:28s} id={mr.i32(p+0xBC)} pos=({x:.0f},{y:.0f}) vars={str(summary)[:220]}")

    mr.close()


if __name__ == "__main__":
    main()
