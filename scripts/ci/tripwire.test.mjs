import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import { KINDS, Namer, RECORDER, kindOf, namedWaits, nearestSymbols, openTripwire, plainName, readTripwire } from "../lib/tripwire.mjs";
import { agreedLines, checkBaseline, compareRuns, isIdle, listOf, readBaseline, siteOf, whyLeftOut } from "../lib/tripwire-list.mjs";
import { countByService, serviceOf } from "../lib/tripwire-services.mjs";
import { UsageError, countAt, fromReport, graphicsLibraries, group, orderProblems, parseArgs, recorderEnv, selftestProblems, testBinaries, timesOf, unwatched } from "./tripwire.mjs";

const HEADER = 312;
const MODULE = 280;
const ENTRY = 1488;

function recording({ modules = [], entries = [], steps = [], noted = steps.length, dropped = 0, journal = 16, allThreads = 0, pid = 7 } = {}) {
  const entriesAt = HEADER + MODULE * 4;
  const journalAt = entriesAt + ENTRY * 8;
  const file = Buffer.alloc(journalAt + journal * 8);
  file.writeBigUInt64LE(0x3330455249575254n, 0);
  [HEADER, MODULE, ENTRY, 4, 8, 160, journal, 0, modules.length, entries.length].forEach((value, index) => file.writeUInt32LE(value, 8 + index * 4));
  [dropped, noted, pid, allThreads].forEach((value, index) => file.writeBigUInt64LE(BigInt(value), 48 + index * 8));
  file.write("/opt/ardia/ardia", 80);
  modules.forEach(({ path, id }, index) => {
    const at = HEADER + index * MODULE;
    file.writeUInt32LE(id.length / 2, at + 24);
    file.write(id, at + 28, "hex");
    file.write(path, at + 48);
  });
  entries.forEach(({ kind, call, target = "", count = 1, nanos = 0, longest = 0, first = 0, frames = [], unwound = frames.length }, index) => {
    const at = entriesAt + index * ENTRY;
    file.writeBigUInt64LE(BigInt(index + 1), at);
    file.writeBigUInt64LE(BigInt(count), at + 8);
    [KINDS.indexOf(kind), frames.length, unwound].forEach((value, field) => file.writeUInt32LE(value, at + 16 + field * 4));
    [nanos, longest, first].forEach((value, field) => file.writeBigUInt64LE(BigInt(value), at + 32 + field * 8));
    file.write(call, at + 56);
    file.write(target, at + 88);
    frames.forEach(([module, offset], frame) => file.writeBigUInt64LE((BigInt(module) << 48n) | BigInt(offset), at + 208 + frame * 8));
  });
  steps.forEach(([slot, thread], number) => {
    file.writeUInt32LE(slot, journalAt + (number % journal) * 8);
    file.writeUInt32LE(thread, journalAt + (number % journal) * 8 + 4);
  });
  return file;
}

function inFolder(work) {
  const folder = mkdtempSync(join(tmpdir(), "tripwire-test-"));
  try {
    return work(folder);
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
}

function saved(folder, contents) {
  const path = join(folder, "7-ardia.tripwire");
  writeFileSync(path, recording(contents));
  return path;
}

const entries = [
  { kind: "file", call: "open", target: "/data/session.json" },
  { kind: "poll", call: "poll", target: "socket:/run/bus" },
];

test("the waits between two points are the ones entered there, by the main thread only", () => {
  inFolder((folder) => {
    saved(folder, { entries, steps: [[0, 7], [1, 7], [1, 9], [1, 7], [0, 7]] });
    const table = openTripwire(folder, 7);
    assert.equal(table.mark(), 5);
    assert.deepEqual(table.waits({ from: 1, to: 4 }).map(({ call, count }) => [call, count]), [["poll", 2]]);
    assert.deepEqual(table.waits({ from: 1, to: 4, on: "session" }), []);
    assert.deepEqual(table.waits({ on: "/run/bus" }).map(({ target }) => target), ["socket:/run/bus"]);
    assert.deepEqual(table.waits({ kind: "file" }).map(({ count }) => count), [2]);
    table.close();
  });
});

test("a stretch the recording no longer holds is an error, never a shorter answer", () => {
  inFolder((folder) => {
    const table = readTripwire(saved(folder, { entries, journal: 4, steps: Array.from({ length: 6 }, () => [0, 7]) }));
    assert.throws(() => table.waits({ from: 0 }), /only holds the last 4 waits/);
    assert.equal(table.waits({ from: 2 })[0].count, 4);
    assert.throws(() => table.waits({ from: 5, to: 9 }), /no such points/);
    table.close();
  });
});

test("a full, foreign or cut recording is refused", () => {
  inFolder((folder) => {
    const full = readTripwire(saved(folder, { entries, steps: [[0, 7]], dropped: 2 }));
    assert.throws(() => full.waits(), /lost 2 waits/);
    full.close();
    const path = join(folder, "8-other.tripwire");
    writeFileSync(path, Buffer.alloc(4096));
    assert.throws(() => readTripwire(path), /not a tripwire recording/);
    writeFileSync(path, recording({ entries }).subarray(0, 2000));
    assert.throws(() => readTripwire(path), /cut short/);
    assert.throws(() => openTripwire(folder, 99), /process 99 recorded nothing/);
  });
});

test("symbols are the nearest one at or below, and hashes don't change a name", () => {
  const listing = ["0000000000001000 T first", "0000000000001100 t second", "0000000000001200 D data", "0000000000001300 W third"].join("\n");
  const names = nearestSymbols(listing, [0xfff, 0x1000, 0x10ff, 0x1250, 0x9999]);
  assert.deepEqual([...names], [[0xfff, ""], [0x1000, "first"], [0x10ff, "first"], [0x1250, "second"], [0x9999, "third"]]);
  assert.equal(plainName("ardia_app::boot::run::h0123456789abcdef"), "ardia_app::boot::run");
  assert.equal(plainName("ardia_app[0123456789abcdef]::boot::run"), "ardia_app::boot::run");
});

test("the recorder's own frames are left out, and frames it guessed are marked", () => {
  inFolder((folder) => {
    const modules = [{ path: `/tmp/${RECORDER}`, id: "aa11" }, { path: "/none/ardia", id: "bb22" }];
    const table = readTripwire(saved(folder, { modules, entries: [{ kind: "file", call: "open", frames: [[0, 16], [0, 32], [1, 64], [0xffff, 5]], unwound: 3 }], steps: [[0, 7]] }));
    const [wait] = namedWaits(table, table.waits(), new Namer());
    assert.deepEqual(wait.stack, [{ name: "ardia+0x40", module: "ardia", guessed: false }, { name: "?", module: "?", guessed: true }]);
    assert.deepEqual(group([wait, wait]).map(({ count, stack }) => [count, stack]), [[2, ["ardia+0x40", "~?"]]]);
    table.close();
  });
});

test("kinds and layout match the recorder's header", () => {
  const header = readFileSync(new URL("../tripwire/recorder.h", import.meta.url), "utf8");
  const listed = [...header.matchAll(/^ {2}TRIPWIRE_([A-Z]+)(?: = 1)?,$/gm)].map(([, name]) => name.toLowerCase());
  assert.deepEqual(KINDS.slice(1), listed);
  assert.match(header, /TRIPWIRE_MAGIC 0x3330455249575254ull/);
});

test("the recorder never asks a file system about a handle before it writes the wait down", () => {
  for (const name of ["linux.c", "posix.h", "recorder.c"]) {
    const source = readFileSync(new URL(`../tripwire/${name}`, import.meta.url), "utf8");
    assert.doesNotMatch(source, /raw5?\(SYS_(fstat|newfstatat|fstatfs|lseek)\b/, name);
    for (const [call] of source.matchAll(/raw5?\(SYS_statx\b[^;]*;/g)) assert.match(call, /AT_STATX_DONT_SYNC, STATX_TYPE,/, name);
  }
});

test("the recorder goes before anything already preloaded", () => {
  const env = recorderEnv("/r.so", "/out", { program: "ardia", allThreads: true }, { LD_PRELOAD: "/other.so" }, "linux");
  assert.equal(env.LD_PRELOAD, "/r.so:/other.so");
  assert.equal(env.ARDIA_TRIPWIRE_PROGRAM, "ardia");
  assert.equal(env.ARDIA_TRIPWIRE_THREADS, "all");
  assert.equal(recorderEnv("/r.so", "/out", {}, {}, "linux").LD_PRELOAD, "/r.so");
  assert.throws(() => recorderEnv("/r", "/out", {}, {}, "darwin"), /no recorder for darwin/);
});

test("the selftest fails when nothing was seen", () => {
  assert.ok(selftestProblems([], [0, 0, 0]).length > 10);
});

test("a call that may block and isn't watched is named, under its older names too", () => {
  const called = ["__fxstatat64", "__xstat", "statx", "open64", "pidfd_spawnp", "futimens", "pthread_cond_timedwait", "pthread_mutex_lock", "__read_chk", "memcpy", "pthread_mutex_unlock", "pthread_cond_signal", "closedir", "openlog", "posix_spawnattr_init", "sem_post"];
  assert.deepEqual(unwatched(called, new Set()), ["__fxstatat64", "__read_chk", "__xstat", "futimens", "open64", "pidfd_spawnp", "pthread_cond_timedwait", "pthread_mutex_lock", "statx"]);
  assert.deepEqual(unwatched(called, new Set(called)), []);
  assert.throws(() => parseArgs(["unwatched"]), /needs a library/);
});

test("options are checked", () => {
  assert.deepEqual(parseArgs(["run", "--out", "o", "--", "a", "--b"]).command, ["a", "--b"]);
  assert.throws(() => parseArgs(["run", "--out", "o"]), UsageError);
  assert.throws(() => parseArgs(["report"]), UsageError);
  assert.throws(() => parseArgs(["report", "--nope"]), UsageError);
  assert.throws(() => parseArgs([]), UsageError);
});

test("each wait counts for exactly one service", () => {
  const cases = [
    [{ kind: "file", target: "/home/a/dbus/file" }, "disk"],
    [{ kind: "file", target: "/proc/self/maps" }, "kernel"],
    [{ kind: "poll", target: "socket:/run/user/1000/bus" }, "desktop bus"],
    [{ kind: "poll", target: "socket:@/tmp/.X11-unix/X99" }, "display server"],
    [{ kind: "join" }, "own thread"],
  ];
  for (const [wait, service] of cases) assert.equal(serviceOf(wait), service, JSON.stringify(wait));
  assert.deepEqual(countByService([{ kind: "join", count: 2 }, { kind: "lock", count: 1 }, { kind: "file", count: 4 }]), { disk: 4, "own thread": 3 });
});

test("every binary of the test archive keeps its names, once", () => {
  const manifest = { executables: [["a", "b", "debug/deps/two", "f"]], standard: [["a", "b", ["lib"], "debug/deps/one", "f"], ["a", "c", ["lib"], "debug/deps/two", "f"]] };
  assert.deepEqual(testBinaries(manifest), ["debug/deps/one", "debug/deps/two"]);
  assert.throws(() => parseArgs(["symbols", "--out", "o"]), /--manifest and --target/);
});

const frames = (...names) => names.map((name) => ({ name: name.replace(/^~/, ""), guessed: name.startsWith("~") }));

test("a wait belongs to the nearest function of ours, not to the plumbing under it", () => {
  assert.equal(siteOf(frames("std::fs::read", "ardia_fs::read_text", "ardia_app::boot::run")), "ardia_fs::read_text");
  assert.equal(siteOf(frames("<std::fs::File as std::io::Read>::read", "gpui::app::App::update", "ardia_ui::window::open::{{closure}}")), "gpui::app::App::update < ardia_ui::window::open");
  assert.equal(siteOf(frames("std::sys::futex::wait", "gpui::text::shape")), "gpui::text::shape");
  assert.equal(siteOf(frames("libX11.so.6+0x1234", "~ardia_app::boot::run")), "libX11.so.6");
});

test("runs are compared by which lines they have, not by how often", () => {
  const wait = (name, count) => ({ kind: "file", target: "/a", count, stack: frames(name) });
  const { always, sometimes } = compareRuns([listOf([wait("ardia_app::a", 3), wait("ardia_app::b", 1)]), listOf([wait("ardia_app::a", 9)])]);
  assert.deepEqual(always.map(({ line, counts }) => [line, counts]), [["disk\tfile\tardia_app::a", [3, 9]]]);
  assert.deepEqual(sometimes.map(({ counts }) => counts), [[1, 0]]);
});

test("the event loop waiting for work is idle, and the same wait inside a handler is not", () => {
  const run = ["g_io_channel_new_file", "g_main_context_iteration", "base::MessagePumpGlib::Run(base::MessagePump::Delegate*)"];
  assert.ok(isIdle({ kind: "poll", stack: frames(...run, "~main") }));
  assert.ok(!isIdle({ kind: "poll", stack: frames("xcb_wait_for_reply64", "ardia_ui::draw", ...run, "main") }));
  assert.ok(!isIdle({ kind: "poll", stack: frames("xcb_wait_for_reply64", "ardia_ui::draw", ...run.slice(1), "~main") }));
  assert.ok(!isIdle({ kind: "poll", stack: frames("g_dbus_send", "ardia_ui::draw", ...run) }));
  assert.ok(!isIdle({ kind: "poll", stack: [{ name: "g_poll", module: "libgio-2.0.so.0" }, ...frames(...run.slice(1)).map((one) => ({ ...one, module: "x" }))] }));
  assert.ok(!isIdle({ kind: "file", stack: frames(...run) }));
  assert.equal(listOf([{ kind: "poll", target: "", count: 1, stack: frames(...run) }]).size, 0);
});

test("the event loop's own function never names a wait that a view asked for", () => {
  assert.equal(siteOf(frames("gpui_wgpu::renderer::present", "ardia_app_host::host_loop::fd_ready")), "gpui_wgpu::renderer::present");
  assert.equal(siteOf(frames("gpui_linux::x11::display::new", "<ardia_ui::View>::render_root", "ardia_app_host::host_loop::fd_ready")), "gpui_linux::x11::display::new < <ardia_ui::View>::render_root");
});

test("only waits that depend on timing are left out, and each says why", () => {
  const wait = (kind, name) => ({ kind, target: "", count: 1, stack: frames(name) });
  const guard = "ardiacore::linux_hand_off::GuardProfile(int)";
  for (const one of [wait("lock", "ardia_app::a"), wait("sleep", guard), wait("pipe", "base::MessagePumpGlib::ScheduleWork()"), wait("file", "ardia_profile::platform::freeze::platform::reading"), wait("file", "ardia_profile::platform::freeze::platform::head::<256: usize, ardia_profile::platform::freeze::platform::reading::{closure#0}>")]) {
    assert.ok(whyLeftOut(one));
    assert.equal(listOf([one]).size, 0);
  }
  const views = "<gpui_linux::linux::x11::native_views::X11NativeViews>::";
  assert.ok(whyLeftOut(wait("poll", `${views}view_destroyed`)));
  assert.ok(whyLeftOut({ ...wait("poll", ""), stack: frames(`${views}parent_of`, "ardia_ui::window::native_views::release") }));
  assert.equal(whyLeftOut(wait("poll", `${views}parent_of`)), undefined);
  assert.ok(whyLeftOut({ ...wait("file", "ardia_app::a"), target: "/memfd:pool (deleted)" }));
  for (const one of [wait("file", guard), wait("sleep", "ardia_app::a"), wait("file", "ardia_app::a"), wait("pipe", "ardia_app::a"), wait("join", "ardia_app::a")]) {
    assert.equal(whyLeftOut(one), undefined);
    assert.equal(listOf([one]).size, 1);
  }
});

test("a new wait fails, and so does a listed one that is gone", () => {
  const wait = (name) => ({ kind: "file", target: "/a", count: 1, stack: frames(name) });
  const baseline = readBaseline("disk\tfile\tardia_app::a\ndisk\tfile\tardia_app::b\n");
  assert.deepEqual(checkBaseline(baseline, listOf([wait("ardia_app::a"), wait("ardia_app::b")])), { added: [], gone: [], unseen: [] });
  assert.deepEqual(checkBaseline(baseline, listOf([wait("ardia_app::a"), wait("ardia_app::c")])), { added: ["disk\tfile\tardia_app::c"], gone: ["disk\tfile\tardia_app::b"], unseen: [] });
  assert.throws(() => readBaseline("b\na\n"), /sorted/);
  assert.throws(() => readBaseline("a\na\n"), /sorted/);
  assert.throws(() => parseArgs(["check", "one.jsonl"]), /--baseline/);
});

const ownThread = (name) => ({ kind: "condition", target: "", count: 1, stack: frames(name) });
const fileRead = (name, target = "/a") => ({ kind: "file", target, count: 1, stack: frames(name) });

test("a wait for our own thread may be absent, but a new one fails like any other", () => {
  const baseline = readBaseline("disk\tfile\tardia_app::a\nown thread\tcondition\tardia_app::b\n");
  assert.deepEqual(checkBaseline(baseline, listOf([fileRead("ardia_app::a")])), { added: [], gone: [], unseen: ["own thread\tcondition\tardia_app::b"] });
  assert.deepEqual(checkBaseline(baseline, listOf([fileRead("ardia_app::a"), ownThread("ardia_app::c")])).added, ["own thread\tcondition\tardia_app::c"]);
});

test("a lock inside the graphics driver is left out in six functions of the renderer, and nowhere else", () => {
  const locked = (site, module = "libvulkan_lvp.so", kind = "condition") => ({ kind, target: "", count: 1, stack: [{ name: "syscall", module: "libc.so.6", guessed: false }, { name: "vk_icdGetInstanceProcAddr", module, guessed: false }, ...frames(site, "ardia_ui::open_browser_window")] });
  const acquire = "<gpui_wgpu::wgpu_renderer::WgpuRenderer>::acquire_frame";
  assert.ok(whyLeftOut(locked(acquire)));
  assert.equal(whyLeftOut(locked(acquire, "libardia_app.so")), undefined);
  assert.equal(whyLeftOut(locked(acquire, "libvulkan_lvp.so", "join")), undefined);
  for (const site of [`${acquire}_again`, "<gpui_wgpu::wgpu_renderer::WgpuRenderer>::draw", "gpui_wgpu::fast::frame::draw_scene", "ardia_app::a"]) assert.equal(whyLeftOut(locked(site)), undefined, site);
});

test("a baseline holds what the runs agree on, and every wait for our own threads that any of them had", () => {
  const one = listOf([fileRead("ardia_app::a"), ownThread("ardia_app::b")]);
  const two = listOf([fileRead("ardia_app::a"), ownThread("ardia_app::c")]);
  assert.deepEqual(agreedLines([one, two]), { lines: ["disk\tfile\tardia_app::a", "own thread\tcondition\tardia_app::b", "own thread\tcondition\tardia_app::c"], differing: [] });
  assert.deepEqual(agreedLines([one, listOf([ownThread("ardia_app::b")])]).differing.map(({ line }) => line), ["disk\tfile\tardia_app::a"]);
  assert.throws(() => parseArgs(["check", "--baseline", "list.txt", "one.jsonl", "two.jsonl"]), /one file/);
  assert.equal(parseArgs(["check", "--baseline", "list.txt", "--write", "one.jsonl", "two.jsonl"]).files.length, 2);
});

test("files of the graphics card and its driver's cache are left out by name, and nothing beside them", () => {
  for (const target of ["/sys/dev/char/226:0/device/uevent", "/sys/class/drm/card0/device/boot_vga", "/sys/devices/system/cpu/cpu3/cpu_capacity", "/home/a/.cache/mesa_shader_cache/24/be29"]) {
    assert.ok(whyLeftOut(fileRead("ardia_app::a", target)), target);
  }
  for (const target of ["/sys/class/power_supply", "/home/a/.cache/other/24/be29", "/proc/self/exe"]) assert.equal(whyLeftOut(fileRead("ardia_app::a", target)), undefined, target);
  const inDriver = { kind: "join", target: "", count: 1, stack: [{ name: "vk_icdGetInstanceProcAddr", module: "libvulkan_lvp.so", guessed: false }] };
  assert.ok(whyLeftOut(inDriver));
  assert.equal(whyLeftOut({ ...inDriver, kind: "file" }), undefined);
  assert.equal(whyLeftOut({ ...inDriver, stack: [...inDriver.stack, ...frames("ardia_app::a")] }), undefined);
});

test("names the compiler makes up don't change a line", () => {
  assert.equal(siteOf(frames("base::DoDeleteFile(int) [clone .llvm.5852818821589715821]")), "base::DoDeleteFile(int)");
  assert.equal(siteOf(frames("FcDirCacheProcess.llvm.15949932700537877032")), "FcDirCacheProcess");
  assert.equal(siteOf(frames("base::WorkSourceCheck(_GSource*) [clone .82b7ee5c53bfea88ecb8a08e991a75ab] [clone .cfi]")), "base::WorkSourceCheck(_GSource*)");
});

test("waiting for another thread is never mistaken for a lock and left out", () => {
  const futex = (...names) => ({ kind: "lock", call: "futex", target: "", count: 1, stack: frames(...names) });
  const answer = futex("<std::thread::thread::Thread>::park_timeout", "<std::sync::mpmc::Receiver<()>>::recv_timeout", "ardia_app::boot::shutdown::drain");
  for (const wait of [answer, futex("g_cond_wait", "g_thread_pool_push"), futex("libvulkan.so+0x12")]) assert.equal(kindOf(wait), "condition");
  assert.equal(kindOf({ ...futex("acquire_resource"), call: "futex_lock" }), "lock");
  for (const wait of [futex("<parking_lot::raw_mutex::RawMutex>::lock_slow", "ardia_app::a"), futex("<std::sys::sync::mutex::futex::Mutex>::lock_contended"), futex("partition_alloc::internal::SpinningMutex::AcquireSpinThenBlock()")]) assert.equal(kindOf(wait), "lock");
  assert.deepEqual([...listOf([{ ...answer, kind: kindOf(answer) }]).keys()], ["own thread\tcondition\tardia_app::boot::shutdown::drain"]);
});

test("a count takes in every wait below a function, and only when the stack is sure of it", () => {
  const wait = (count, ...names) => ({ count, stack: frames(...names) });
  const waits = [wait(3, "reply", "views::attach", "render_root"), wait(4, "reply", "views::attach"), wait(5, "reply", "~views::attach")];
  assert.equal(countAt(waits, ["views::attach"]), 7);
  assert.equal(countAt(waits, ["views::attach", "render_root"]), 3);
  assert.throws(() => parseArgs(["count", "a.jsonl"]), /--at/);
});

test("a system library is named without its version, so a system update changes no line", () => {
  const at = (name, module) => ({ name, module, guessed: false });
  assert.equal(siteOf([at("vdp_imp_device_create_x11", "libgallium-25.2.8-0ubuntu0.24.04.5.so")]), "libgallium.so");
  assert.equal(siteOf([at("xcb_wait_for_reply64", "libxcb.so.1.1.0")]), "libxcb.so");
  assert.equal(siteOf([at("libxcb.so.1+0xc8ca", "libxcb.so.1"), at("gpui_linux::x11::ask", "libardia_app.so")]), "gpui_linux::x11::ask");
  assert.equal(siteOf([at("base::PathExists(base::FilePath const&)", "ardia")]), "base::PathExists(base::FilePath const&)");
  const [row] = group([{ kind: "poll", call: "poll", target: "", count: 1, stack: [at("xcb_flush", "libxcb.so.1")] }]);
  assert.equal(siteOf(fromReport(JSON.stringify(row)).stack), "libxcb.so");
});

test("a failure can name the graphics libraries that were loaded", () => {
  assert.deepEqual(graphicsLibraries(["/usr/lib/libEGL.so.1", "/usr/lib/libc.so.6", "libvulkan.so.1", "/usr/lib/libEGL_mesa.so.0", "/usr/lib/libEGL.so.1"]), ["libEGL.so.1", "libEGL_mesa.so.0", "libvulkan.so.1"]);
});

test("one stack that reads both memory and disk keeps the disk wait, in either order", () => {
  const read = (target) => ({ kind: "file", call: "read", target, count: 1, stack: frames("ardia_app::read") });
  for (const pair of [["/memfd:pool (deleted)", "/data/a"], ["/data/a", "/memfd:pool (deleted)"]]) {
    const rows = group(pair.map(read)).map((row) => fromReport(JSON.stringify(row)));
    assert.deepEqual([...listOf(rows).keys()], ["disk\tfile\tardia_app::read"]);
  }
});

test("help after -- belongs to the recorded command", () => {
  const script = new URL("./tripwire.mjs", import.meta.url).pathname;
  const run = (...args) => spawnSync(process.execPath, [script, ...args], { encoding: "utf8" });
  assert.match(run("run", "--help").stdout, /^Records every blocking call/);
  const forwarded = run("run", "--", "program", "--help");
  assert.equal(forwarded.status, 64);
  assert.match(forwarded.stderr, /run needs --out/);
});

test("times add up per line, keep the longest and the first, and rank the slowest first", () => {
  const wait = (name, nanos, longest, first, target = "/a") => ({ kind: "file", call: "read", target, count: 2, nanos, longest, first, stack: frames(name) });
  const rows = group([wait("ardia_app::fast", 10, 9, 5), wait("ardia_app::slow", 40, 30, 7), wait("ardia_app::slow", 50, 20, 6, "/b")]).map((row) => fromReport(JSON.stringify(row)));
  assert.deepEqual(timesOf(rows), [
    { line: "disk\tfile\tardia_app::slow", count: 4, nanos: 90, longest: 30, first: 6 },
    { line: "disk\tfile\tardia_app::fast", count: 2, nanos: 10, longest: 9, first: 5 },
  ]);
  assert.match(timesOf([{ ...wait("ardia_app::x", 1, 1, 1), kind: "lock", target: "" }])[0].line, /^\(not checked\) /);
});

test("two libraries with the same function names stay two lines, in either order", () => {
  const from = (module) => ({ kind: "file", call: "stat", target: "/a", count: 1, stack: [{ name: "read_config", module, guessed: false }, { name: "main", module: "ardia", guessed: false }] });
  for (const pair of [["libfirst.so.1", "libsecond.so.1"], ["libsecond.so.1", "libfirst.so.1"]]) {
    const rows = group(pair.map(from)).map((row) => fromReport(JSON.stringify(row)));
    assert.deepEqual([...listOf(rows).keys()].sort(), ["disk\tfile\tlibfirst.so", "disk\tfile\tlibsecond.so"]);
  }
});

test("the CI step also runs when only the nearest engine is published, and says that it doesn't compare", () => {
  const workflow = readFileSync(new URL("../../.github/workflows/linux.yml", import.meta.url), "utf8");
  const step = workflow.slice(workflow.indexOf("- name: Main-thread waits ("));
  const condition = /^ +if: (.*)$/m.exec(step)[1];
  assert.doesNotMatch(condition, /engine_exact/);
  assert.match(step, /ENGINE_EXACT: \$\{\{ steps\.prep\.outputs\.engine_exact \}\}/);
  const script = readFileSync(new URL("../linux/main-thread-waits.sh", import.meta.url), "utf8");
  assert.match(script, /if \[\[ "\$exact" != true \]\]; then\n  echo "::notice::[^\n]*isn't compared"\n  exit "\$unwatched"/);
  assert.match(script, /^node scripts\/ci\/tripwire\.mjs unwatched "\$library" \|\| unwatched=\$\?$/m, "a call that is not watched still leaves a recording");
});

test("a stripped browser stays unnamed and says so, instead of borrowing its nearest exported name", () => {
  inFolder((folder) => {
    const tool = (name, body) => {
      const path = join(folder, name);
      writeFileSync(path, `#!/bin/sh\n${body}\n`);
      chmodSync(path, 0o755);
      return path;
    };
    const tools = { nm: tool("nm", '[ "$1" = -D ] && echo "0000000000000010 T wrong_neighbour"; exit 0'), filter: tool("filter", "cat") };
    const [browser, library] = ["ardia", "libother.so"].map((name) => {
      writeFileSync(join(folder, name), "");
      return { path: join(folder, name), buildId: "" };
    });
    const namer = new Namer([], tools);
    namer.learn([browser, library], [{ frames: [{ module: 0, offset: 64 }, { module: 1, offset: 64 }] }]);
    assert.equal(namer.name([browser, library], { module: 0, offset: 64 }), "ardia+0x40");
    assert.equal(namer.name([browser, library], { module: 1, offset: 64 }), "wrong_neighbour");
    assert.deepEqual([...namer.withoutSymbols.keys()], ["ardia"]);
    const deleted = { path: join(folder, "gone/ardia"), buildId: "ab12" };
    const later = new Namer([], tools);
    later.learn([deleted, { path: join(folder, "gone/libother.so"), buildId: "cd34" }], [{ frames: [{ module: 0, offset: 64 }, { module: 1, offset: 64 }] }]);
    assert.deepEqual([...later.withoutSymbols], [["ardia", "ab12"]]);
  });
});

test("the self-test notices two calls that changed places inside one function", () => {
  const steps = [["wait_for_a_file", "open", "write", "fstat", "fsync"], ["wait_for_a_condition", "pthread_cond_wait", "pthread_cond_wait", "pthread_mutex_lock", "pthread_join"], ["wait_for_a_socket", "recv", "poll", "poll", "poll"], ["wait_for_a_lock", "futex"], ["wait_for_a_program", "fork", "waitpid"], ["wait_for_a_semaphore", "sem_wait"], ["check_a_file_the_old_way", "fstatat"], ["first_site", "stat"], ["second_site", "stat"], ["look_inside_a_callback", "stat"]].flatMap(([site, ...calls]) => calls.map((call) => ({ site, call })));
  const check = (list) => {
    const waits = list.map(({ site, call }, slot) => ({ slot, call, stack: frames(site, "main") }));
    return orderProblems({ mark: () => list.length, steps: () => list.map((_, slot) => ({ slot })) }, waits);
  };
  assert.deepEqual(check(steps), []);
  const at = steps.findIndex(({ call }) => call === "recv");
  const swapped = [...steps];
  [swapped[at], swapped[at + 1]] = [swapped[at + 1], swapped[at]];
  assert.match(check(swapped)[0], /should be wait_for_a_socket recv, but wait_for_a_socket poll/);
  assert.match(check(steps.slice(0, -1))[0], /look_inside_a_callback stat, but nothing/);
  assert.match(check([...steps, steps.at(-1)])[0], /should be the end/);
});
