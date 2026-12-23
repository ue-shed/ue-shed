"""Shows where a Windows program spends its time, by looking again and again at what its threads are in.

    sample.py [--seconds 10] [--callers <part of a name>] [--top 25] -- <exe> <arguments>

The program needs its .pdb next to it. Build Rust with `CARGO_PROFILE_RELEASE_DEBUG=line-tables-only`, and
Blood with `--release --symbols`: that has names but no lines, and with `--lto full` no names either. All threads are looked at in turn. Those that wait for work
or for each other are only counted; `NtCreateFile` and `NtReadFile` are the disk or Windows itself.

`blood profile` has no sampler for Windows. This one needs no administrator rights and nothing installed.
"""

import argparse
import collections
import ctypes
import re
import subprocess
import sys
import time
from ctypes import wintypes
from pathlib import Path

AMD64 = 0x8664
CONTEXT_CONTROL_AND_INTEGER = 0x100003
# Suspend, resume and read a thread.
THREAD_ACCESS = 0x5A
STACK_DEPTH = 48
# Where winnt.h's CONTEXT for x86-64 keeps these.
CONTEXT_BYTES, FLAGS_AT, RSP_AT, RBP_AT, RIP_AT = 1232, 0x30, 0x98, 0xA0, 0xF8
SYMBOL_NAME_BYTES = 2000
WAITING = re.compile(r"^(Nt|Zw)(WaitFor|DelayExecution|RemoveIoCompletion|YieldExecution)")


class Address(ctypes.Structure):
    _fields_ = [("offset", ctypes.c_uint64), ("segment", wintypes.WORD), ("mode", ctypes.c_int)]


class Frame(ctypes.Structure):
    _fields_ = [
        ("pc", Address), ("return_", Address), ("frame", Address), ("stack", Address), ("backing", Address),
        ("function", ctypes.c_void_p), ("parameters", ctypes.c_uint64 * 4), ("far", wintypes.BOOL),
        ("virtual", wintypes.BOOL), ("reserved", ctypes.c_uint64 * 3), ("help", ctypes.c_uint64 * 16),
    ]


class Symbol(ctypes.Structure):
    _fields_ = [
        ("size", wintypes.ULONG), ("type", wintypes.ULONG), ("reserved", ctypes.c_uint64 * 2),
        ("index", wintypes.ULONG), ("bytes", wintypes.ULONG), ("base", ctypes.c_uint64), ("flags", wintypes.ULONG),
        ("value", ctypes.c_uint64), ("address", ctypes.c_uint64), ("register", wintypes.ULONG),
        ("scope", wintypes.ULONG), ("tag", wintypes.ULONG), ("name_bytes", wintypes.ULONG),
        ("most_name_bytes", wintypes.ULONG), ("name", ctypes.c_char * SYMBOL_NAME_BYTES),
    ]


class Line(ctypes.Structure):
    _fields_ = [
        ("size", wintypes.DWORD), ("key", ctypes.c_void_p), ("number", wintypes.DWORD),
        ("file", ctypes.c_char_p), ("address", ctypes.c_uint64),
    ]


class ThreadEntry(ctypes.Structure):
    _fields_ = [
        ("size", wintypes.DWORD), ("usage", wintypes.DWORD), ("thread", wintypes.DWORD),
        ("process", wintypes.DWORD), ("priority", wintypes.LONG), ("change", wintypes.LONG), ("flags", wintypes.DWORD),
    ]


def libraries():
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    help_ = ctypes.WinDLL("dbghelp", use_last_error=True)
    handle, dword, address = wintypes.HANDLE, wintypes.DWORD, ctypes.c_uint64
    for function, result, arguments in (
        (kernel.OpenThread, handle, [dword, wintypes.BOOL, dword]),
        (kernel.CloseHandle, wintypes.BOOL, [handle]),
        (kernel.SuspendThread, dword, [handle]),
        (kernel.ResumeThread, dword, [handle]),
        (kernel.GetThreadContext, wintypes.BOOL, [handle, ctypes.c_void_p]),
        (kernel.CreateToolhelp32Snapshot, handle, [dword, dword]),
        (kernel.Thread32First, wintypes.BOOL, [handle, ctypes.POINTER(ThreadEntry)]),
        (kernel.Thread32Next, wintypes.BOOL, [handle, ctypes.POINTER(ThreadEntry)]),
        (help_.SymSetOptions, dword, [dword]),
        (help_.SymInitialize, wintypes.BOOL, [handle, ctypes.c_char_p, wintypes.BOOL]),
        (help_.SymRefreshModuleList, wintypes.BOOL, [handle]),
        (help_.SymCleanup, wintypes.BOOL, [handle]),
        (help_.SymFromAddr, wintypes.BOOL, [handle, address, ctypes.POINTER(address), ctypes.POINTER(Symbol)]),
        (help_.SymGetLineFromAddr64, wintypes.BOOL, [handle, address, ctypes.POINTER(dword), ctypes.POINTER(Line)]),
        (help_.StackWalk64, wintypes.BOOL, [dword, handle, handle, ctypes.POINTER(Frame)] + [ctypes.c_void_p] * 5),
    ):
        function.restype, function.argtypes = result, arguments
    return kernel, help_


def short_name(name):
    """A symbol's name as it is in the source: Rust adds a hash, Blood its package and one or two."""
    name = re.sub(r"(?:_[0-9a-f]{16,})?[$_][0-9a-f]{32,}$", "", name)
    name = re.sub(r"^blood\$(?:\w+?_(?=[a-z]\w*\.))?", "", name)
    return re.sub(r"::h[0-9a-f]{16}$", "", name)


class Sampler:
    def __init__(self, process, folder):
        self.kernel, self.help = libraries()
        self.id, self.handle = process.pid, wintypes.HANDLE(int(process._handle))
        self.threads = {}
        # winnt.h wants a CONTEXT on a 16-byte boundary.
        self.memory = ctypes.create_string_buffer(CONTEXT_BYTES + 16)
        self.context = (ctypes.addressof(self.memory) + 15) & ~15
        self.names, self.lines = {}, {}
        # Undecorated names, loaded when needed, with lines.
        self.help.SymSetOptions(0x2 | 0x4 | 0x10)
        if not self.help.SymInitialize(self.handle, str(folder).encode(), False):
            raise ctypes.WinError(ctypes.get_last_error())

    def find_threads(self):
        snapshot = self.kernel.CreateToolhelp32Snapshot(4, 0)
        entry = ThreadEntry(size=ctypes.sizeof(ThreadEntry))
        found, more = set(), self.kernel.Thread32First(snapshot, ctypes.byref(entry))
        while more:
            if entry.process == self.id:
                found.add(entry.thread)
            more = self.kernel.Thread32Next(snapshot, ctypes.byref(entry))
        self.kernel.CloseHandle(snapshot)
        for gone in self.threads.keys() - found:
            self.kernel.CloseHandle(self.threads.pop(gone))
        for new in found - self.threads.keys():
            if thread := self.kernel.OpenThread(THREAD_ACCESS, False, new):
                self.threads[new] = thread

    def stack(self, thread):
        """The addresses a thread is in, innermost first. It stands still only while they are read."""
        if self.kernel.SuspendThread(thread) == 0xFFFFFFFF:
            return []
        try:
            ctypes.memset(self.context, 0, CONTEXT_BYTES)
            ctypes.c_uint32.from_address(self.context + FLAGS_AT).value = CONTEXT_CONTROL_AND_INTEGER
            if not self.kernel.GetThreadContext(thread, self.context):
                return []
            frame = Frame()
            for part, at in ((frame.pc, RIP_AT), (frame.stack, RSP_AT), (frame.frame, RBP_AT)):
                part.offset, part.mode = ctypes.c_uint64.from_address(self.context + at).value, 3
            table = ctypes.cast(self.help.SymFunctionTableAccess64, ctypes.c_void_p)
            base = ctypes.cast(self.help.SymGetModuleBase64, ctypes.c_void_p)
            found = []
            while len(found) < STACK_DEPTH and self.help.StackWalk64(
                AMD64, self.handle, thread, ctypes.byref(frame), self.context, None, table, base, None
            ) and frame.pc.offset:
                found.append(frame.pc.offset)
            return found
        finally:
            self.kernel.ResumeThread(thread)

    def name(self, address):
        if address not in self.names:
            symbol, past = Symbol(size=88, most_name_bytes=SYMBOL_NAME_BYTES - 1), ctypes.c_uint64()
            known = self.help.SymFromAddr(self.handle, address, ctypes.byref(past), ctypes.byref(symbol))
            self.names[address] = short_name(symbol.name.decode(errors="replace")) if known else hex(address)
        return self.names[address]

    def line(self, address):
        if address not in self.lines:
            line, past = Line(size=ctypes.sizeof(Line)), wintypes.DWORD()
            known = self.help.SymGetLineFromAddr64(self.handle, address, ctypes.byref(past), ctypes.byref(line))
            file = re.split(r"[\\/]", line.file.decode(errors="replace"))[-1] if known else "?"
            self.lines[address] = f"{file}:{line.number}" if known else file
        return self.lines[address]


def sample(process, folder, seconds):
    sampler = Sampler(process, folder)
    stacks, end, threads_at, modules_at = [], time.monotonic() + seconds, 0.0, 0.0
    while process.poll() is None and (now := time.monotonic()) < end:
        if now >= modules_at:
            # Fails until Windows has loaded the program.
            loaded = sampler.help.SymRefreshModuleList(sampler.handle)
            modules_at = now + (0.5 if loaded else 0.001)
            if not loaded:
                continue
        if now >= threads_at:
            sampler.find_threads()
            threads_at = now + 0.05
        for thread in list(sampler.threads.values()):
            if found := sampler.stack(thread):
                stacks.append(found)
        time.sleep(0.0005)
    return sampler, stacks


def show(title, counts, total, top):
    print(title)
    for name, count in counts.most_common(top):
        print(f"{100 * count / total:5.1f}%  {name[:150]}")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--seconds", type=float, default=10, help="stop the program after this long")
    parser.add_argument("--callers", help="also show who calls the functions with this in their name")
    parser.add_argument("--top", type=int, default=25)
    parser.add_argument("command", nargs="+", metavar="exe")
    args = parser.parse_args()
    exe = Path(args.command[0]).resolve()
    # Cargo turns dashes into underscores.
    if not any((exe.parent / f"{stem}.pdb").exists() for stem in (exe.stem, exe.stem.replace("-", "_"))):
        sys.exit(f"{exe.with_suffix('.pdb')} is missing, so there are no names to show")
    process = subprocess.Popen([exe, *args.command[1:]], stdout=subprocess.DEVNULL)
    try:
        sampler, stacks = sample(process, exe.parent, args.seconds)
        # Names are looked up in the program, so before it is gone.
        own, lines, within, callers = (collections.Counter() for _ in range(4))
        waiting = 0
        for stack in stacks:
            names = [sampler.name(address) for address in stack]
            if WAITING.match(names[0]):
                waiting += 1
                continue
            own[names[0]] += 1
            lines[f"{sampler.line(stack[0]):30} {names[0]}"] += 1
            within.update(set(names))
            at = next((at for at, name in enumerate(names) if args.callers and args.callers in name), None)
            if at is not None:
                callers[" < ".join(names[at:at + 5])] += 1
        sampler.help.SymCleanup(sampler.handle)
    finally:
        process.kill()
        process.wait()
    busy = len(stacks) - waiting
    if not busy:
        sys.exit("the program ended before a busy thread was seen")
    print(f"{busy} samples of busy threads, {waiting} of waiting ones")
    show("in the function itself:", own, busy, args.top)
    show("in it or what it calls:", within, busy, args.top)
    if any(line != "?" for line in sampler.lines.values()):
        show("by line:", lines, busy, args.top)
    if args.callers:
        show(f"callers of {args.callers}:", callers, busy, args.top)


if __name__ == "__main__":
    main()
