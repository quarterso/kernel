"""Makes the files beside it: python3 -I make.py

The sample program of apps/kernel/crash-sample with the variables of an RTOS added, and 4 KB of RAM at 0x20004000 with its
tasks. Nothing of it ran on a chip. The layouts are those of the public sources: Zephyr's subsys/debug/thread_info.c and
include/zephyr/kernel/thread.h, FreeRTOS's tasks.c, list.h and portable/GCC/ARM_CM4F/port.c. The offsets of the structs are
made up, as every configuration has its own, and the ELF says them. The numbers that the tests expect are worked out by hand
from what is written here.
"""

import struct
from pathlib import Path

HERE = Path(__file__).resolve().parent
SAMPLE = (HERE / "../../../crash-sample/thermometer.elf").resolve().read_bytes()
RAM = 0x20004000
NONE = 0xFFFFFFFF


def w(*v):
    return struct.pack(f"<{len(v)}I", *v)


class Debug:
    """One unit of DWARF 4 with structs, arrays, pointers and variables."""

    ABBREV = bytes(
        [1, 0x11, 1, 0, 0]
        + [2, 0x24, 0, 0x03, 0x08, 0x0B, 0x0B, 0x3E, 0x0B, 0, 0]  # base type: name, size, encoding
        + [3, 0x0F, 0, 0x49, 0x13, 0, 0]  # pointer: type
        + [4, 0x13, 1, 0x03, 0x08, 0x0B, 0x0B, 0, 0]  # struct: name, size
        + [5, 0x0D, 0, 0x03, 0x08, 0x49, 0x13, 0x38, 0x0B, 0, 0]  # member: name, type, place
        + [6, 0x01, 1, 0x49, 0x13, 0, 0]  # array: type
        + [7, 0x21, 0, 0x37, 0x0B, 0, 0]  # its count
        + [8, 0x34, 0, 0x03, 0x08, 0x49, 0x13, 0x02, 0x18, 0, 0]  # variable: name, type, location
        + [0]
    )

    def __init__(self):
        self.body = bytearray([1])
        self.later = []

    def here(self):
        return 11 + len(self.body)

    def base(self, name, size, kind):
        at = self.here()
        self.body += bytes([2]) + name.encode() + bytes([0, size, kind])
        return at

    def pointer(self, to):
        at = self.here()
        self.body += bytes([3])
        self.later.append((len(self.body), to))
        self.body += w(to if isinstance(to, int) else 0)
        return at

    def struct(self, name, size, members):
        at = self.here()
        self.body += bytes([4]) + name.encode() + bytes([0, size])
        for n, t, o in members:
            self.body += bytes([5]) + n.encode() + b"\0" + w(t) + bytes([o])
        self.body += b"\0"
        return at

    def array(self, of, count):
        at = self.here()
        self.body += bytes([6]) + w(of) + bytes([7, count, 0])
        return at

    def variable(self, name, ty, at):
        self.body += bytes([8]) + name.encode() + b"\0" + w(ty) + bytes([5, 3]) + w(at)

    def point(self, name, at):
        """The pointers that were made before their struct."""
        for i, to in self.later:
            if to == name:
                self.body[i : i + 4] = w(at)

    def unit(self, abbrev):
        body = bytes(self.body) + b"\0"
        return struct.pack("<IHIB", len(body) + 7, 4, abbrev, 4) + body


def elf(name, rename, symbols, debug, constant=(0, b"")):
    """The sample with one function renamed, new variables (name, address, size), more debug information, and a constant."""
    b = bytearray(SAMPLE)
    shoff, shnum, strndx = struct.unpack_from("<I", b, 0x20)[0], *struct.unpack_from("<HH", b, 0x30)
    heads = [list(struct.unpack_from("<10I", b, shoff + 40 * i)) for i in range(shnum)]
    body = lambda h: bytes(b[h[4] : h[4] + h[5]])
    names = body(heads[strndx])
    of = lambda h: names[h[0] :].split(b"\0")[0].decode()
    by = {of(h): h for h in heads}
    strings = bytearray(names)

    def string(s):
        strings.extend(s.encode() + b"\0")
        return len(strings) - len(s) - 1

    table = bytearray(body(by[".symtab"]))
    for i in range(0, len(table), 16):
        at = struct.unpack_from("<I", table, i)[0]
        if names[at:].split(b"\0")[0].decode() == rename[0]:
            struct.pack_into("<I", table, i, string(rename[1]))
    text = heads.index(by[".rodata"])
    heads.append([string(".noinit"), 8, 3, RAM, 0, 0x1000, 0, 0, 4, 0])
    noinit = len(heads) - 1
    if constant[1]:
        heads.append([string("dbg_thread_info"), 1, 2, constant[0], len(b), len(constant[1]), 0, 0, 4, 0])
        text = len(heads) - 1
        b += constant[1]
    for n, at, size in symbols:
        table += struct.pack("<IIIBBH", string(n), at, size, 0x11, 0, noinit if at >= RAM else text)
    more = {".symtab": bytes(table), ".strtab": None, ".debug_info": body(by[".debug_info"]) + debug.unit(len(body(by[".debug_abbrev"]))), ".debug_abbrev": body(by[".debug_abbrev"]) + Debug.ABBREV}
    for n, data in more.items():
        data = bytes(strings) if data is None else data
        b += b"\0" * (-len(b) % 4)
        by[n][4], by[n][5] = len(b), len(data)
        b += data
    b += b"\0" * (-len(b) % 4)
    struct.pack_into("<I", b, 0x20, len(b))
    struct.pack_into("<H", b, 0x30, len(heads))
    for h in heads:
        b += w(*h)
    (HERE / name).write_bytes(b)


class Memory:
    def __init__(self):
        self.b = bytearray(0x1000)

    def put(self, at, data):
        self.b[at - RAM : at - RAM + len(data)] = data


# What the crash in crash-sample/crash.txt has on its stack.
CRASH = w(0x080000DC, 0x080000BC, 0x706D6574, 0, 0, 0x08000077, 0x08000050, 0x21000000, 0, 0, 0, 0x0800009B)
# A task that is in temperature(1), called by show_all(2) in its second round: s is BOARD.sensors + 1 = 0x080000c4.
INSIDE = w(0x080000C4, 0x080000BC, 0x40012444, 0, 0, 0x08000077, 0x08000050, 0x21000000)
KEPT = w(2, 1, 0x20000000, 7, 8, 9, 10, 11)


def zephyr():
    m = Memory()
    main, worker, idle = RAM + 0x100, RAM + 0x180, RAM + 0x200
    kernel = bytearray(0x20)
    struct.pack_into("<I", kernel, 0x08, main)
    struct.pack_into("<I", kernel, 0x18, idle)
    m.put(RAM, kernel)

    def thread(at, name, state, prio, psp, stack, size, after, kept=bytes(32)):
        t = bytearray(0x74)
        t[0x0D], t[0x0E] = state, prio & 0xFF
        t[0x28:0x48] = kept
        struct.pack_into("<I", t, 0x48, psp)
        struct.pack_into("<II", t, 0x50, stack, size)
        struct.pack_into("<I", t, 0x5C, after)
        t[0x60 : 0x60 + len(name)] = name
        m.put(at, t)

    # The saved registers of the thread that runs are those of its last switch, and wrong now.
    thread(main, b"main", 0, -1, 0x20004F00, 0x20004C00, 0x400, 0)
    thread(worker, b"worker", 2, 5, 0x200044D0, 0x20004400, 0x100, main, KEPT)
    thread(idle, b"idle", 0x80, 15, 0x200047E0, 0x20004700, 0x100, worker)
    m.put(0x20004C00, b"\xaa" * 0x200)
    m.put(0x20004FD0, CRASH)
    m.put(0x20004400, b"\xaa" * 0x80)
    m.put(0x200044D0, INSIDE + w(0, 0, 0, 0x0800009B))
    m.put(0x20004700, b"\xaa" * 0xE0)
    m.put(0x200047E0, w(0, 0, 0, 0, 0, 0, 0x0800008E, 0x01000000))
    (HERE / "zephyr-ram.bin").write_bytes(m.b)

    def types(whole):
        d = Debug()
        u32, u8, i8, char = d.base("unsigned int", 4, 7), d.base("unsigned char", 1, 8), d.base("signed char", 1, 6), d.base("char", 1, 8)
        info = d.struct("_thread_stack_info", 12, [("start", u32, 0), ("size", u32, 4), ("delta", u32, 8)])
        if not whole:
            d.struct("k_thread", 0x74, [("stack_info", info, 0x50)])
            return d
        next_ = d.pointer("k_thread")
        # In Zephyr the priority lies in a struct in a union, and both have no name.
        inner = d.struct("", 2, [("prio", i8, 0), ("sched_locked", u8, 1)])
        union = d.struct("", 2, [("", inner, 0), ("preempt", u8, 0)])
        base = d.struct("_thread_base", 0x28, [("user_options", u8, 0x0C), ("thread_state", u8, 0x0D), ("", union, 0x0E)])
        saved = d.struct("_callee_saved", 0x24, [(f"v{i + 1}", u32, 4 * i) for i in range(8)] + [("psp", u32, 0x20)])
        arch = d.struct("_thread_arch", 4, [("basepri", u32, 0)])
        name = d.array(char, 16)
        d.point("k_thread", d.struct("k_thread", 0x74, [("base", base, 0), ("callee_saved", saved, 0x28), ("stack_info", info, 0x50), ("next_thread", next_, 0x5C), ("name", name, 0x60), ("arch", arch, 0x70)]))
        cpus = d.array(d.struct("_cpu", 0x18, [("nested", u32, 0), ("current", next_, 8)]), 1)
        d.variable("_kernel", d.struct("z_kernel", 0x20, [("cpus", cpus, 0), ("threads", next_, 0x18)]), RAM)
        return d

    # subsys/debug/thread_info.c: version, current, threads, entry, next, state, options, priority, stack pointer, name, arch,
    # two for the FPU, EXC_RETURN, one for ARC. 0xffffffff: not there in this configuration.
    offsets = w(1, 0x08, 0x18, NONE, 0x5C, 0x0D, 0x0C, 0x0E, 0x48, 0x60, 0x70, NONE, NONE, NONE, NONE)
    rename = ("Fault_Handler", "z_thread_entry")
    kernel = ("_kernel", RAM, 0x20)
    table = [("_kernel_thread_info_offsets", 0x08000100, len(offsets)), ("_kernel_thread_info_num_offsets", 0x08000100 + len(offsets), 4)]
    elf("zephyr.elf", rename, [kernel] + table, types(False), (0x08000100, offsets + w(len(offsets) // 4)))
    elf("zephyr-types.elf", rename, [kernel], types(True))


def freertos():
    m = Memory()
    at = {"uxCurrentNumberOfTasks": RAM, "pxCurrentTCB": RAM + 4, "xSchedulerRunning": RAM + 8, "pxReadyTasksLists": RAM + 0x10, "xDelayedTaskList1": RAM + 0x80, "xDelayedTaskList2": RAM + 0x94, "xPendingReadyList": RAM + 0xA8, "xSuspendedTaskList": RAM + 0xBC, "xTasksWaitingTermination": RAM + 0xD0, "queue": RAM + 0xE4}
    sense, log, net, idle = (RAM + 0x100 + 0x60 * i for i in range(4))
    m.put(RAM, w(4, sense, 1))
    where = {}

    def fill(list_, items):
        """A List_t with its items: each is a ListItem_t in a task, at +4 for its state and at +24 for its event."""
        ring = [list_ + 8] + [i for i, _ in items] + [list_ + 8]
        m.put(list_, w(len(items), list_ + 8, NONE, ring[1], ring[-2]))
        for n, (i, owner) in enumerate(items):
            m.put(i, w(0, ring[n + 2], ring[n], owner, list_))

    def task(tcb, name, priority, top, stack, end, notify=0):
        t = bytearray(76)
        struct.pack_into("<I", t, 0, top)
        struct.pack_into("<II", t, 44, priority, stack)
        t[52 : 52 + len(name)] = name
        struct.pack_into("<I", t, 68, end)
        t[72] = notify
        m.put(tcb, t)

    task(sense, b"sense", 3, 0x20004F00, 0x20004C00, 0x20004FF8)
    task(log, b"log", 1, 0x2000449C, 0x20004400, 0x200044F8)
    task(net, b"net", 2, 0x20004614, 0x20004500, 0x200046F8)
    task(idle, b"IDLE", 0, 0x200047B4, 0x20004700, 0x200047F8)
    for i in range(5):
        fill(at["pxReadyTasksLists"] + 20 * i, {0: [(idle + 4, idle)], 3: [(sense + 4, sense)]}.get(i, []))
    fill(at["xDelayedTaskList1"], [(log + 4, log)])
    fill(at["xSuspendedTaskList"], [(net + 4, net)])
    # net waits for a queue without a time limit: its event item is in the list of the queue.
    fill(at["queue"], [(net + 24, net)])
    for n in ("xDelayedTaskList2", "xPendingReadyList", "xTasksWaitingTermination"):
        fill(at[n], [])

    # portable/GCC/ARM_CM4F/port.c, xPortPendSVHandler: from pxTopOfStack up r4 to r11 and EXC_RETURN, s16 to s31 when bit 4 of
    # EXC_RETURN is 0, and then what the core saved: 8 words, or 26 with those of the FPU.
    frame = w(0, 0, 0, 0x0800008F)
    for a, n in ((0x20004400, 0x80), (0x20004500, 0x100), (0x20004700, 0xB4), (0x20004C00, 0x200)):
        m.put(a, b"\xa5" * n)
    m.put(0x2000449C, KEPT + w(0xFFFFFFFD) + INSIDE + frame)
    m.put(0x20004614, KEPT + w(0xFFFFFFED) + w(*range(16)) + INSIDE + w(*range(18)) + frame)
    # One that never ran: pc is the beginning of its function, and lr is prvTaskExitError.
    m.put(0x200047B4, bytes(32) + w(0xFFFFFFFD) + w(0, 0, 0, 0, 0, 0x0800008F, 0x0800005E, 0x01000000))
    m.put(0x20004FD0, CRASH)
    (HERE / "freertos-ram.bin").write_bytes(m.b)

    d = Debug()
    u32, u8, char, long_ = d.base("unsigned int", 4, 7), d.base("unsigned char", 1, 8), d.base("char", 1, 8), d.base("long", 4, 5)
    void = d.pointer("void")
    item_ = d.pointer("xLIST_ITEM")
    item = d.struct("xLIST_ITEM", 20, [("xItemValue", u32, 0), ("pxNext", item_, 4), ("pxPrevious", item_, 8), ("pvOwner", void, 12), ("pxContainer", void, 16)])
    d.point("xLIST_ITEM", item)
    d.point("void", u32)
    mini = d.struct("xMINI_LIST_ITEM", 12, [("xItemValue", u32, 0), ("pxNext", item_, 4), ("pxPrevious", item_, 8)])
    list_ = d.struct("xLIST", 20, [("uxNumberOfItems", u32, 0), ("pxIndex", item_, 4), ("xListEnd", mini, 8)])
    stack, name, state = d.pointer(u32), d.array(char, 16), d.array(u8, 1)
    tcb = d.struct("tskTaskControlBlock", 76, [("pxTopOfStack", stack, 0), ("xStateListItem", item, 4), ("xEventListItem", item, 24), ("uxPriority", u32, 44), ("pxStack", stack, 48), ("pcTaskName", name, 52), ("pxEndOfStack", stack, 68), ("ucNotifyState", state, 72)])
    tcb_, ready = d.pointer(tcb), d.array(list_, 5)
    kind = {"uxCurrentNumberOfTasks": (u32, 4), "pxCurrentTCB": (tcb_, 4), "xSchedulerRunning": (long_, 4), "pxReadyTasksLists": (ready, 100)}
    symbols = []
    for n, a in at.items():
        if n != "queue":
            ty, size = kind.get(n, (list_, 20))
            d.variable(n, ty, a)
            symbols.append((n, a, size))
    elf("freertos.elf", ("Fault_Handler", "prvTaskExitError"), symbols, d)


zephyr()
freertos()
