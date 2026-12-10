"""Read-only live Win32 ReadProcessMemory probe for VaultoftheVoid.exe (GameMaker YYC)."""

import ctypes
import ctypes.wintypes as wt
import struct
import subprocess
import time
from pathlib import Path

EXE = Path(r"D:\Steam\steamapps\common\Vault of the Void\VaultoftheVoid.exe")
DATA_WIN = Path(r"D:\Steam\steamapps\common\Vault of the Void\data.win")

# Exact static RVAs extracted from VaultoftheVoid.exe
RVA_CURRENT_ROOM = 0x01F58690
RVA_GLOBAL_OBJ   = 0x02060A10
RVA_MAP_ARRAY    = 0x02066D68
RVA_LIST_ARRAY   = 0x02066D78
RVA_LIST_COUNT   = 0x02066D80
RVA_VAR_NAMEMAP  = 0x02069A10
RVA_RUN_ROOM     = 0x0237D210
RVA_WELL_INDEX   = 0x0237F488
RVA_WELL_STATE   = 0x0237F490
RVA_RANDOM_SEED  = 0x0237F8D0

PROCESS_VM_READ = 0x0010
PROCESS_QUERY_INFORMATION = 0x0400

k32 = ctypes.WinDLL("kernel32", use_last_error=True)
psapi = ctypes.WinDLL("psapi", use_last_error=True)

k32.OpenProcess.restype = wt.HANDLE
k32.OpenProcess.argtypes = [wt.DWORD, wt.BOOL, wt.DWORD]
k32.ReadProcessMemory.restype = wt.BOOL
k32.ReadProcessMemory.argtypes = [wt.HANDLE, wt.LPCVOID, wt.LPVOID, ctypes.c_size_t, ctypes.POINTER(ctypes.c_size_t)]
k32.CloseHandle.argtypes = [wt.HANDLE]
psapi.EnumProcessModulesEx.restype = wt.BOOL
psapi.EnumProcessModulesEx.argtypes = [wt.HANDLE, ctypes.POINTER(wt.HMODULE), wt.DWORD, ctypes.POINTER(wt.DWORD), wt.DWORD]
psapi.GetModuleBaseNameW.restype = wt.DWORD
psapi.GetModuleBaseNameW.argtypes = [wt.HANDLE, wt.HMODULE, wt.LPWSTR, wt.DWORD]


def load_data_win_names():
    dw = DATA_WIN.read_bytes()
    pos = 8
    chunks = {}
    while pos < len(dw):
        cname = dw[pos:pos+4].decode("latin1")
        csz = struct.unpack_from("<I", dw, pos + 4)[0]
        chunks[cname] = (pos + 8, csz)
        pos += 8 + csz

    def read_cstr(off):
        e = dw.find(b"\x00", off)
        return dw[off:e].decode("utf-8", "replace") if e > off else ""

    def list_names(cname):
        off, _ = chunks[cname]
        cnt = struct.unpack_from("<I", dw, off)[0]
        ptrs = struct.unpack_from(f"<{cnt}I", dw, off + 4)
        return [read_cstr(struct.unpack_from("<I", dw, p)[0]) for p in ptrs]

    return list_names("ROOM"), list_names("OBJT")


class MemReader:
    def __init__(self, pid: int):
        self.h = k32.OpenProcess(PROCESS_VM_READ | PROCESS_QUERY_INFORMATION, False, pid)
        if not self.h:
            raise OSError(f"OpenProcess failed: {ctypes.get_last_error()}")
        self.base = self._find_base("VaultoftheVoid.exe")

    def close(self):
        if self.h:
            k32.CloseHandle(self.h)
            self.h = None

    def _find_base(self, target: str) -> int:
        mods = (wt.HMODULE * 256)()
        needed = wt.DWORD()
        if not psapi.EnumProcessModulesEx(self.h, mods, ctypes.sizeof(mods), ctypes.byref(needed), 0x03):
            raise OSError(f"EnumProcessModulesEx failed: {ctypes.get_last_error()}")
        cnt = needed.value // ctypes.sizeof(wt.HMODULE)
        buf = ctypes.create_unicode_buffer(260)
        for i in range(cnt):
            if psapi.GetModuleBaseNameW(self.h, mods[i], buf, 260):
                if buf.value.lower() == target.lower():
                    return mods[i]
        raise RuntimeError(f"Module {target} not found")

    def read(self, addr: int, n: int) -> bytes:
        if addr < 0x10000 or n <= 0:
            return b""
        buf = ctypes.create_string_buffer(n)
        got = ctypes.c_size_t()
        ok = k32.ReadProcessMemory(self.h, ctypes.c_void_p(addr), buf, n, ctypes.byref(got))
        if not ok:
            return b""
        return buf.raw[:got.value]

    def u32(self, addr: int) -> int:
        b = self.read(addr, 4)
        return struct.unpack("<I", b)[0] if len(b) == 4 else 0

    def i32(self, addr: int) -> int:
        b = self.read(addr, 4)
        return struct.unpack("<i", b)[0] if len(b) == 4 else 0

    def u64(self, addr: int) -> int:
        b = self.read(addr, 8)
        return struct.unpack("<Q", b)[0] if len(b) == 8 else 0

    def f64(self, addr: int) -> float:
        b = self.read(addr, 8)
        return struct.unpack("<d", b)[0] if len(b) == 8 else 0.0

    def cstr(self, addr: int, maxlen: int = 128) -> str:
        b = self.read(addr, maxlen)
        if not b:
            return ""
        nul = b.find(b"\x00")
        if nul >= 0:
            b = b[:nul]
        return b.decode("utf-8", "replace")

    def read_var_names(self) -> dict[int, str]:
        """Walk g_VarNameMap (CHashMap<const char*, int>) to build var_id -> name."""
        map_ptr = self.u64(self.base + RVA_VAR_NAMEMAP)
        if not map_ptr:
            return {}
        cap = self.u32(map_ptr)
        mask = self.u32(map_ptr + 8)
        elems = self.u64(map_ptr + 0x10)
        if cap == 0 or cap > 200000 or not elems:
            return {}
        raw = self.read(elems, cap * 24)
        out = {}
        for i in range(len(raw) // 24):
            val, key_ptr, h = struct.unpack_from("<QQI", raw, i * 24)
            if h != 0 and key_ptr > 0x10000:
                vid = val & 0xFFFFFFFF
                name = self.cstr(key_ptr, 80)
                if name:
                    out[vid] = name
        return out

    def decode_rvalue(self, raw16: bytes):
        if len(raw16) < 16:
            return None
        val_u64, flags, kind = struct.unpack("<QII", raw16)
        k = kind & 0xFFFFFF
        if k == 0:  # REAL (double)
            return struct.unpack("<d", raw16[:8])[0]
        elif k == 1:  # STRING (RefString* -> +0x00 const char*)
            if val_u64 > 0x10000:
                sp = self.u64(val_u64)
                return self.cstr(sp, 96) if sp > 0x10000 else ""
            return ""
        elif k == 7:  # INT32
            return struct.unpack("<i", raw16[:4])[0]
        elif k == 10:  # INT64
            return struct.unpack("<q", raw16[:8])[0]
        elif k == 13:  # BOOL
            return bool(struct.unpack("<d", raw16[:8])[0] > 0.5)
        elif k == 5:  # UNDEFINED
            return None
        elif k == 2:  # ARRAY
            return f"<Array@0x{val_u64:x}>"
        elif k == 6:  # OBJECT/STRUCT
            return f"<Struct@0x{val_u64:x}>"
        elif k == 14:  # REF (e.g. ds_list / ds_map / instance handle!)
            return f"<Ref(t={flags})={val_u64 & 0xFFFFFFFF}>"
        else:
            return f"<Kind({k})=0x{val_u64:x}>"

    def read_yyobj_vars(self, obj_ptr: int, var_names: dict[int, str]) -> dict[str, object]:
        hm_ptr = self.u64(obj_ptr + 0x48)
        if not hm_ptr or hm_ptr < 0x10000:
            return {}
        cap = self.u32(hm_ptr)
        elems = self.u64(hm_ptr + 0x10)
        if cap == 0 or cap > 100000 or not elems:
            return {}
        raw = self.read(elems, cap * 16)
        out = {}
        for i in range(len(raw) // 16):
            rv_ptr, key, h = struct.unpack_from("<QII", raw, i * 16)
            if h != 0 and rv_ptr > 0x10000:
                vid = key
                name = var_names.get(vid, f"var_{vid}")
                rv = self.read(rv_ptr, 16)
                out[name] = self.decode_rvalue(rv)
        return out

    def read_ds_list(self, list_id: int) -> list:
        arr = self.u64(self.base + RVA_LIST_ARRAY)
        cnt = self.u32(self.base + RVA_LIST_COUNT)
        if not arr or list_id < 0 or list_id >= cnt:
            return []
        clist = self.u64(arr + list_id * 8)
        if not clist:
            return []
        sz = self.i32(clist + 8)
        items_ptr = self.u64(clist + 0x18)
        if sz <= 0 or sz > 2000 or not items_ptr:
            return []
        raw = self.read(items_ptr, sz * 16)
        return [self.decode_rvalue(raw[i*16:(i+1)*16]) for i in range(len(raw) // 16)]

    def walk_instances(self) -> list[int]:
        room_ptr = self.u64(self.base + RVA_RUN_ROOM)
        if not room_ptr:
            return []
        cur = self.u64(room_ptr + 0x88)
        out = []
        seen = set()
        while cur and cur > 0x10000 and cur not in seen and len(out) < 500:
            seen.add(cur)
            out.append(cur)
            cur = self.u64(cur + 0x1A0)
        return out


def find_votv_pid() -> int | None:
    out = subprocess.check_output(
        ["powershell", "-Command", "(Get-Process -Name 'VaultoftheVoid' -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty Id)"],
        text=True,
    ).strip()
    return int(out) if out.isdigit() else None


def main():
    rooms, objs = load_data_win_names()
    launched = False
    pid = find_votv_pid()
    if not pid:
        subprocess.Popen([str(EXE)], cwd=str(EXE.parent))
        launched = True
        for _ in range(30):
            time.sleep(0.5)
            pid = find_votv_pid()
            if pid:
                break
        time.sleep(5.0)
        pid = find_votv_pid()
    if not pid:
        raise RuntimeError("Could not find running VaultoftheVoid.exe")

    try:
        mr = MemReader(pid)
        print(f"Attached PID={pid} Base=0x{mr.base:x}")

        room_id = mr.i32(mr.base + RVA_CURRENT_ROOM)
        room_name = rooms[room_id] if 0 <= room_id < len(rooms) else f"#{room_id}"
        print(f"Current Room: {room_id} ({room_name})")

        seed = mr.u32(mr.base + RVA_RANDOM_SEED)
        widx = mr.u32(mr.base + RVA_WELL_INDEX)
        wstate = struct.unpack("<16I", mr.read(mr.base + RVA_WELL_STATE, 64))
        print(f"WELL512a: seed={seed} index={widx} state[0..4]={wstate[:4]}")

        vnames = mr.read_var_names()
        print(f"Loaded {len(vnames)} GML variable names from g_VarNameMap!")

        g_ptr = mr.u64(mr.base + RVA_GLOBAL_OBJ)
        gvars = mr.read_yyobj_vars(g_ptr, vnames)
        print(f"Read {len(gvars)} global.* variables! Sample combat/deck/player globals:")
        for k in sorted(gvars.keys()):
            if any(w in k.lower() for w in ("deck", "hand", "discard", "enemy", "battle", "player", "turn", "energy", "threat", "seed", "card", "spell", "potion", "void", "class", "run", "hp")):
                print(f"  global.{k} = {gvars[k]!r}")

        insts = mr.walk_instances()
        print(f"\nWalked {len(insts)} live CInstance objects in {room_name}!")
        for p in insts[:10]:
            # Check common CInstance fields around +0x80..+0x120
            iv = mr.read_yyobj_vars(p, vnames)
            print(f"  CInst@0x{p:x}: {len(iv)} vars -> {list(iv.keys())[:8]}")

        mr.close()
    finally:
        if launched:
            subprocess.run(
                ["powershell", "-Command", "Get-Process -Name 'VaultoftheVoid' -ErrorAction SilentlyContinue | Stop-Process -Force"],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )


if __name__ == "__main__":
    main()
