#!/usr/bin/env python3
"""Checks .wasm files against what vera20k needs to seat them as bots.

Mirrors the load checks of vera20k bbc59d12b3 that a bot meets (imports
updated to RFC 0001 0.6.7 / SDK f7ba08a and RFC 0003 through `vera:sim@1.2`)
(crates/wasm-ext/src/module.rs `check` and `SimModuleOn::load`,
src/sim/ext_modules/rules.rs `add_bot`; RFC 0001 sections 3, 6j, 15.4) and
the Bots file-name rule, without the engine:

- file name: at most 64 bytes, ends in .wasm, first character a letter or
  digit, only letters, digits, '-', '_', '.' and space; at most 8 MiB;
- imports: functions of module "vera:sim@1.0", "vera:sim@1.1" or "vera:sim@1.2" (one of
  them per module) with known names only; the inference imports only from
  1.1 or 1.2 (infer_submit_at requires 1.2), and only with a `vera.models` section;
- no start section; the memory, if any, exported as "memory" and at most
  32 MiB initially;
- lifecycle exports with the engine's signatures; no `on_rules`;
- no `vera.vars` section (a bot declares no variables);
- at most 20,000 functions, no body over 1 MiB;
- no passive data segments, element segments in the MVP form only;
- every instruction within the accepted set (RFC 0001 section 3): the MVP
  plus sign extension, non-trapping float-to-int, multi-value block types,
  `memory.copy` and `memory.fill`; `call_indirect` and `memory.*` with the
  single-zero-byte MVP encoding.

Not checked: operand types (the engine runs a full validator). The
`target_features` section is not used: rustc's prebuilt libraries list
features (reference types) even when no instruction needs them.

Usage: check-wasm.py FILE.wasm...   (exit 0 when every file passes)
Python 3.9+, standard library only.
"""
import os
import re
import sys

SIM_MODULE = "vera:sim@1.0"
SIM_MODULE_1_1 = "vera:sim@1.1"
SIM_MODULE_1_2 = "vera:sim@1.2"
# crates/wasm-ext/abi/src/lib.rs IMPORTS at bbc59d12b3, plus budget_left
# (RFC 0001 0.6.7, vera20k main 0fea5e4bb6).
IMPORTS = {
    "frame", "random", "log", "has_kind", "lookup", "name_of", "get",
    "get_many", "set", "modify", "unmodify", "var_get", "var_set", "find",
    "action", "trigger_create", "trigger_remove", "trigger_bind",
    "trigger_unbind", "rules_get", "rules_set", "send_notify", "order",
    "ini_register", "budget_left",
}
# RFC 0003 (vera:sim@1.1): INFER_IMPORTS of crates/wasm-ext/abi/src/lib.rs
# (feature/deterministic-int-inference 8b8e84c3ca).
INFER_IMPORTS = {"infer_info", "infer_run", "infer_submit", "infer_take"}
I32, I64 = 0x7F, 0x7E
# Export name -> (params, results) the engine calls it with.
LIFECYCLE = {
    "vera_init": ((), ()),
    "on_scenario_start": ((), ()),
    "on_frame": ((), ()),
    "on_events": ((I32, I32), ()),
    "on_decide": ((I32, I32), ()),
    "on_message": ((I64, I32, I32), ()),
}
VALTYPES = {0x7F, 0x7E, 0x7D, 0x7C}
# Opcodes without immediates: control (unreachable, nop, else, end,
# return, drop, select), comparisons, arithmetic, conversions and sign
# extension (0x45..0xC4).
PLAIN = {0x00, 0x01, 0x05, 0x0B, 0x0F, 0x1A, 0x1B} | set(range(0x45, 0xC5))
MAX_MODULE_BYTES = 8 << 20
MAX_MEMORY_BYTES = 32 << 20  # Limits::BOT
MAX_FUNCTIONS = 20_000
MAX_BODY_BYTES = 1 << 20
PAGE = 64 << 10
NAME_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9 ._-]*\.wasm$")


class Reader:
    def __init__(self, data, pos=0, end=None):
        self.data, self.pos = data, pos
        self.end = len(data) if end is None else end

    def byte(self):
        if self.pos >= self.end:
            raise ValueError("truncated")
        b = self.data[self.pos]
        self.pos += 1
        return b

    def u32(self):
        result = shift = 0
        while True:
            b = self.byte()
            result |= (b & 0x7F) << shift
            if not b & 0x80:
                return result
            shift += 7
            if shift > 35:
                raise ValueError("bad LEB128")

    def s33(self):
        # Signed LEB128 up to 64 bits; only its length matters here.
        for _ in range(10):
            if not self.byte() & 0x80:
                return
        raise ValueError("bad LEB128")

    def bytes(self, n):
        if self.pos + n > self.end:
            raise ValueError("truncated")
        out = self.data[self.pos:self.pos + n]
        self.pos += n
        return out

    def name(self):
        return self.bytes(self.u32()).decode("utf-8")

    def limits(self):
        flags = self.byte()
        low = self.u32()
        high = self.u32() if flags & 1 else None
        return flags, low, high

    def skip_const_expr(self):
        # Constant expressions end at 0x0B; MVP forms only.
        while True:
            op = self.byte()
            if op == 0x0B:
                return
            if op == 0x41:  # i32.const
                self.s33()
            elif op == 0x23:  # global.get
                self.u32()
            elif op == 0x42:  # i64.const
                self.s33()
            elif op == 0x43:
                self.bytes(4)
            elif op == 0x44:
                self.bytes(8)
            else:
                raise ValueError("constant expression op 0x%02x" % op)


def check_body(b):
    """Why body `b` uses an instruction the engine rejects, or None."""
    for _ in range(b.u32()):
        b.u32()
        if b.byte() not in VALTYPES:
            return "local of a non-numeric type"
    while b.pos < b.end:
        at = b.pos
        op = b.byte()
        if op in PLAIN:
            continue
        if op in (0x02, 0x03, 0x04):  # block, loop, if
            if b.data[b.pos] in VALTYPES or b.data[b.pos] == 0x40:
                b.pos += 1
            else:
                b.s33()  # multi-value type index
        elif op in (0x0C, 0x0D, 0x10) or 0x20 <= op <= 0x24:
            b.u32()  # br, br_if, call, local.*, global.*
        elif op == 0x0E:  # br_table
            for _ in range(b.u32() + 1):
                b.u32()
        elif op == 0x11:  # call_indirect
            b.u32()
            if b.byte() != 0x00:
                return "call_indirect at %#x without the MVP zero byte (reference types)" % at
        elif 0x28 <= op <= 0x3E:  # loads and stores
            b.u32()
            b.u32()
        elif op in (0x3F, 0x40):  # memory.size, memory.grow
            if b.byte() != 0x00:
                return "memory instruction at %#x without the MVP zero byte" % at
        elif op in (0x41, 0x42):
            b.s33()
        elif op == 0x43:
            b.bytes(4)
        elif op == 0x44:
            b.bytes(8)
        elif op == 0xFC:
            sub = b.u32()
            if sub <= 7:  # non-trapping float-to-int
                continue
            if sub == 10 and b.bytes(2) == b"\0\0":  # memory.copy
                continue
            if sub == 11 and b.byte() == 0:  # memory.fill
                continue
            return "instruction 0xFC %d at %#x (only memory.copy and memory.fill)" % (sub, at)
        else:
            return "instruction 0x%02X at %#x outside the accepted set" % (op, at)
    return None


def check(path, name=None):
    """The reasons `path` cannot be seated as a bot named `name` (default:
    its own file name); empty when it can."""
    errors = []
    name = name or os.path.basename(path)
    if len(name.encode()) > 64 or not NAME_RE.match(name):
        errors.append("file name %r breaks the Bots name rule" % name)
    with open(path, "rb") as f:
        data = f.read()
    if len(data) > MAX_MODULE_BYTES:
        errors.append("%d bytes, limit %d" % (len(data), MAX_MODULE_BYTES))
    if data[:8] != b"\0asm\x01\0\0\0":
        return errors + ["not a Wasm 1 module"]
    r = Reader(data, 8)
    types, func_types, imported_funcs = [], [], 0
    import_modules, infer_used = set(), False
    exports, memories, customs = {}, [], {}
    while r.pos < r.end:
        sid = r.byte()
        size = r.u32()
        s = Reader(data, r.pos, r.pos + size)
        r.pos += size
        if sid == 0:
            cname = s.name()
            customs[cname] = data[s.pos:s.end]
        elif sid == 1:  # type
            for _ in range(s.u32()):
                if s.byte() != 0x60:
                    errors.append("non-function type")
                    break
                params = tuple(s.byte() for _ in range(s.u32()))
                results = tuple(s.byte() for _ in range(s.u32()))
                types.append((params, results))
        elif sid == 2:  # import
            for _ in range(s.u32()):
                module, field, kind = s.name(), s.name(), s.byte()
                if kind == 0:
                    s.u32()
                    imported_funcs += 1
                elif kind == 1:
                    s.byte()
                    s.limits()
                elif kind == 2:
                    s.limits()
                elif kind == 3:
                    s.bytes(2)
                if module not in (SIM_MODULE, SIM_MODULE_1_1, SIM_MODULE_1_2):
                    errors.append("unsupported import %s::%s" % (module, field))
                    continue
                import_modules.add(module)
                if kind != 0:
                    errors.append("imports non-function %s" % field)
                elif field in INFER_IMPORTS and module in (SIM_MODULE_1_1, SIM_MODULE_1_2):
                    infer_used = True
                elif field == "infer_submit_at" and module == SIM_MODULE_1_2:
                    infer_used = True
                elif field not in IMPORTS:
                    errors.append("imports unknown function %s from %s" % (field, module))
        elif sid == 3:  # function
            func_types = [s.u32() for _ in range(s.u32())]
            if len(func_types) > MAX_FUNCTIONS:
                errors.append("%d functions, limit %d" % (len(func_types), MAX_FUNCTIONS))
        elif sid == 5:  # memory
            memories = [s.limits() for _ in range(s.u32())]
        elif sid == 7:  # export
            for _ in range(s.u32()):
                ename, kind, index = s.name(), s.byte(), s.u32()
                exports[ename] = (kind, index)
        elif sid == 8:
            errors.append("has a start section; export vera_init instead")
        elif sid == 9:  # element
            for _ in range(s.u32()):
                flags = s.u32()
                if flags != 0:
                    errors.append("element segment flags %d (MVP form is 0)" % flags)
                    break
                s.skip_const_expr()
                for _ in range(s.u32()):
                    s.u32()
        elif sid == 10:  # code
            for i in range(s.u32()):
                body = s.u32()
                if body > MAX_BODY_BYTES:
                    errors.append("a %d-byte function body" % body)
                why = check_body(Reader(data, s.pos, s.pos + body))
                if why:
                    errors.append("function %d: %s" % (imported_funcs + i, why))
                s.pos += body
        elif sid == 11:  # data
            for _ in range(s.u32()):
                flags = s.u32()
                if flags == 1:
                    errors.append("passive data segment")
                    break
                if flags == 2:
                    s.u32()
                s.skip_const_expr()
                length = s.u32()
                s.pos += length
    if memories:
        if len(memories) > 1:
            errors.append("%d memories" % len(memories))
        if exports.get("memory", (None,))[0] != 2:
            errors.append("defines a memory but does not export it as \"memory\"")
        if memories[0][1] * PAGE > MAX_MEMORY_BYTES:
            errors.append("initial memory %d pages over the bot limit" % memories[0][1])
    if "on_rules" in exports:
        errors.append("exports on_rules; a bot does not run at the rules stage")
    for ename, want in LIFECYCLE.items():
        if ename not in exports:
            continue
        kind, index = exports[ename]
        local = index - imported_funcs
        if kind != 0 or not 0 <= local < len(func_types) or types[func_types[local]] != want:
            errors.append("export %s does not have the engine's signature" % ename)
    if "vera.vars" in customs:
        errors.append("declares variables (vera.vars); a bot declares none")
    if len(import_modules) > 1:
        errors.append("mixed import versions: " + ", ".join(sorted(import_modules)))
    if infer_used and "vera.models" not in customs:
        errors.append("imports inference without declaring vera.models")
    return errors


def main(paths):
    if not paths:
        sys.exit(__doc__)
    failed = 0
    for path in paths:
        try:
            errors = check(path)
        except (OSError, ValueError, UnicodeDecodeError) as e:
            errors = ["cannot read: %s" % e]
        if errors:
            failed += 1
            for e in errors:
                print("FAIL %s: %s" % (path, e))
        else:
            print("ok   %s" % path)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main(sys.argv[1:])
