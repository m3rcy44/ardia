#!/usr/bin/env node
// Records every blocking call a program's main thread enters, without changing the program.
//
//   scripts/ci/tripwire.mjs build --out LIBRARY
//   scripts/ci/tripwire.mjs selftest
//   scripts/ci/tripwire.mjs unwatched LIBRARY…
//   scripts/ci/tripwire.mjs symbols --manifest FILE --target DIR --out DIR
//   scripts/ci/tripwire.mjs run --out DIR [--program NAME] [--all-threads] -- <command> [args…]
//   scripts/ci/tripwire.mjs report --out DIR [--symbols DIR]… [--program NAME] [--under TEXT] [--top N] [--json FILE]
//   scripts/ci/tripwire.mjs compare FILE FILE…
//   scripts/ci/tripwire.mjs times [--top N] FILE
//   scripts/ci/tripwire.mjs count --at TEXT [--at TEXT]… FILE…
//   scripts/ci/tripwire.mjs check --baseline FILE FILE
//   scripts/ci/tripwire.mjs check --baseline FILE --write FILE…
//
// build compiles scripts/tripwire for this OS. selftest proves it sees one call of each kind, with its stack and in order.
// unwatched names the C library calls a Linux library makes that may block and that the recorder doesn't watch.
// symbols keeps the function names of the test binaries gpui-tests.py strips, by build ID, for report's --symbols.
// run preloads it into the command and every program it starts; --program keeps one executable's recordings.
// report --under keeps programs whose path contains TEXT. compare takes report's --json files of the same commit and
// names every line that wasn't in all of them; it fails when there is one.
// times lists each line of report's --json file with its total and longest time, its count, and the second it first
// happened in, slowest first. Times are for ranking on one machine; no check may depend on them.
// count adds up, for each of those files, the waits whose stack has a function containing every TEXT; guessed frames
// don't count.
// check takes one such file and fails on a wait the baseline doesn't list, and on a listed one that is gone, so the
// baseline only shrinks. A listed wait for another of our own threads may be absent, because it happens only when that
// thread is late. --write replaces the baseline with the list these runs agree on, and refuses when they differ in more
// than such waits. Give it runs of one commit from three machines or more.
// --all-threads is for libtest, which runs each test on a thread of its own.
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { countByService, serviceOf } from "../lib/tripwire-services.mjs";
import { agreedLines, checkBaseline, compareRuns, isIdle, lineOf, listOf, readBaseline, whyLeftOut } from "../lib/tripwire-list.mjs";
import { Namer, RECORDER, kindOf, namedWaits, openTripwire, readTripwire, recordings } from "../lib/tripwire.mjs";

const source = resolve(dirname(fileURLToPath(import.meta.url)), "../tripwire");

export class UsageError extends Error {}

const systems = {
  linux: { file: "linux.c", flags: ["-shared", "-Wno-nonnull-compare", "-static-libgcc"], libraries: ["-ldl"], preload: "LD_PRELOAD" },
};

function thisSystem(platform = process.platform) {
  const system = systems[platform];
  if (!system) throw new UsageError(`there is no recorder for ${platform} yet`);
  return system;
}

export function build(out) {
  const { file, flags, libraries } = thisSystem();
  mkdirSync(dirname(resolve(out)), { recursive: true });
  const shared = ["-std=gnu11", "-O2", "-g", "-fPIC", "-fvisibility=hidden", "-fno-omit-frame-pointer", "-Wall", "-Wextra", "-Werror"];
  const done = spawnSync("cc", [...shared, ...flags, "-o", resolve(out), file, "recorder.c", ...libraries], { cwd: source, stdio: ["ignore", "inherit", "inherit"] });
  if (done.status !== 0) throw new Error("compiling the recorder failed");
  return resolve(out);
}

const mayBlock = new RegExp(
  `^(__)?(${[
    "[lf]?x?l?stat(at)?(64)?", "fxstat(at)?(64)?", "statx", "f?statv?fs(64)?", "open(at)?(64|_2)?", "creat(64)?", "fopen(64)?", "freopen(64)?", "p?(read|write)v?(64)?(v2)?", "(read|pread|pread64|recv|poll|readlink|realpath)_chk",
    "fsync", "fdatasync", "sync(fs|_file_range)?", "msync", "f?truncate(64)?", "posix_fallocate(64)?", "fallocate(64)?", "(un|sym)?link(at)?", "rename(at2?)?", "mkdir(at)?", "rmdir", "remove", "mkd?o?s?temp(64)?", "f?chmod(at)?", "[lf]?chown(at)?", "f?utimes?", "futimens", "utimensat", "f?access(at)?", "eaccess", "readlink(at)?", "realpath", "opendir", "readdir(64)?", "scandir(64)?",
    "p?poll", "epoll_p?wait2?", "p?select", "recv(from|m?msg)?", "send(to|m?msg)?", "connect", "accept4?", "getaddrinfo", "gethostby\\w+",
    "wait(pid|id|3|4)?", "(u|nano|clock_nano)?sleep", "sem_(timed|clock)?wait", "pthread_join", "pthread_(timed|clock)join_np", "pthread_cond_(timed|clock)?wait", "pthread_mutex_(timed|clock)?lock",
    "v?fork", "posix_spawnp?", "pidfd_spawnp?", "system", "popen", "splice", "sendfile(64)?", "copy_file_range", "flock", "lockf(64)?", "syscall",
  ].join("|")})$`,
);

export const unwatched = (called, watched) => [...called].filter((name) => mayBlock.test(name) && !watched.has(name)).sort();

function dynamicNames(library, which) {
  const listed = spawnSync("nm", ["-D", which, "--format=posix", library], { encoding: "utf8", maxBuffer: 1 << 28 });
  if (listed.status !== 0) throw new Error(`nm couldn't read ${library}: ${listed.stderr.trim()}`);
  return new Set(listed.stdout.split("\n").filter(Boolean).map((line) => line.split(/[ @]/)[0]));
}

function printUnwatched({ files }) {
  const folder = mkdtempSync(join(tmpdir(), "tripwire-"));
  try {
    const watched = dynamicNames(build(join(folder, "tripwire.so")), "--defined-only");
    const missed = files.flatMap((file) => unwatched(dynamicNames(file, "--undefined-only"), watched).map((name) => `${file.split("/").pop()}: ${name}`));
    for (const line of missed) console.log(`::error::the recorder doesn't watch a call that may block, so its waits would be missing from the list. ${line}`);
    if (!missed.length) console.log(`PASS  every C library call that may block is watched in ${files.map((file) => file.split("/").pop()).join(", ")}`);
    return missed.length ? 1 : 0;
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
}

export function recorderEnv(library, folder, { program, allThreads = false } = {}, base = process.env, platform = process.platform) {
  const { preload } = thisSystem(platform);
  const env = { ...base, [preload]: [library, base[preload]].filter(Boolean).join(":"), ARDIA_TRIPWIRE_DIR: resolve(folder) };
  if (program) env.ARDIA_TRIPWIRE_PROGRAM = program;
  if (allThreads) env.ARDIA_TRIPWIRE_THREADS = "all";
  return env;
}

export function selftestProblems(waits, [before, afterWorker, end]) {
  const problems = [];
  const expect = (kind, call, site, target = "") => {
    const found = waits.find((wait) => wait.kind === kind && wait.call === call && wait.target.includes(target) && wait.stack.some(({ name }) => name === site));
    if (!found) problems.push(`missed ${kind} ${call} in ${site}`);
  };
  expect("file", "open", "wait_for_a_file", "probe");
  expect("file", "write", "wait_for_a_file", "probe");
  expect("file", "fstat", "wait_for_a_file", "probe");
  expect("file", "stat", "first_site", "/no/such/first_site");
  expect("file", "stat", "second_site", "/no/such/second_site");
  expect("flush", "fsync", "wait_for_a_file", "probe");
  expect("condition", "pthread_cond_wait", "wait_for_a_condition");
  expect("join", "pthread_join", "wait_for_a_condition");
  expect("socket", "recv", "wait_for_a_socket", "socket:pair");
  expect("poll", "poll", "wait_for_a_socket", "socket:pair");
  expect("condition", "futex", "wait_for_a_lock", "with a limit");
  expect("process", "fork", "wait_for_a_program");
  expect("process", "waitpid", "wait_for_a_program");
  expect("semaphore", "sem_wait", "wait_for_a_semaphore");
  expect("file", "fstatat", "check_a_file_the_old_way", "probe");
  expect("file", "stat", "main", "/no/such/file");
  expect("file", "stat", "look_inside_a_callback", "/no/such/callback");
  const pause = waits.find((wait) => wait.kind === "sleep");
  if (!(pause?.longest >= 20e6 && pause.nanos >= pause.longest)) problems.push("a pause of 20 ms was not timed");
  if (before < 3) problems.push(`three calls came before the first point, but it reads ${before}`);
  if (afterWorker !== before) problems.push("a worker's file read was recorded as the main thread's");
  if (end <= afterWorker) problems.push("the points don't move");
  if (waits.some((wait) => wait.call.startsWith("send"))) problems.push("a send that can't block was recorded");
  const polls = waits.filter((wait) => wait.kind === "poll").reduce((sum, wait) => sum + wait.count, 0);
  if (polls !== 3) problems.push(`three polls can block, but ${polls} were recorded`);
  if (!waits.some((wait) => wait.kind === "poll" && /^socket:pair .* \+more$/.test(wait.target))) problems.push("a socket at the end of a long poll was cut off, or the cut isn't marked");
  return problems;
}

const selftestOrder = [
  ["wait_for_a_file", "open", "write", "fstat", "fsync"],
  ["wait_for_a_condition", "pthread_cond_wait", "pthread_join"],
  ["wait_for_a_socket", "recv", "poll", "poll", "poll"],
  ["wait_for_a_lock", "futex"],
  ["wait_for_a_program", "fork", "waitpid"],
  ["wait_for_a_semaphore", "sem_wait"],
  ["check_a_file_the_old_way", "fstatat"],
  ["first_site", "stat"],
  ["second_site", "stat"],
  ["look_inside_a_callback", "stat"],
].flatMap(([site, ...calls]) => calls.map((call) => `${site} ${call}`));

export function orderProblems(table, waits) {
  const sites = [...new Set(selftestOrder.map((step) => step.split(" ")[0]))];
  const bySlot = new Map(waits.map((wait) => [wait.slot, { call: wait.call, site: sites.find((site) => wait.stack.some(({ name }) => name === site)) }]));
  const seen = table
    .steps(0, table.mark())
    .map(({ slot }) => bySlot.get(slot))
    .filter((step) => step?.site && step.call !== "pthread_mutex_lock")
    .map(({ site, call }) => `${site} ${call}`)
    .filter((step, index, all) => !(step.endsWith("pthread_cond_wait") && step === all[index - 1]));
  const wrong = selftestOrder.findIndex((step, index) => step !== seen[index]);
  if (wrong === -1 && seen.length === selftestOrder.length) return [];
  const at = wrong === -1 ? selftestOrder.length : wrong;
  return [`call ${at + 1} should be ${selftestOrder[at] ?? "the end"}, but ${seen[at] ?? "nothing"} was recorded`];
}

async function stuckProblems(library, program, folder) {
  const child = spawn(program, ["--stuck"], { env: recorderEnv(library, folder), stdio: ["ignore", "pipe", "inherit"] });
  try {
    const late = AbortSignal.timeout(10_000);
    try {
      await Promise.race([once(child.stdout, "data", { signal: late }), once(child, "exit", { signal: late })]);
    } catch {
      return ["the stuck program never started"];
    }
    const table = openTripwire(folder, child.pid);
    try {
      const deadline = Date.now() + 10_000;
      while (child.exitCode === null && table.mark() === 0 && Date.now() < deadline) await new Promise((next) => setTimeout(next, 10));
      const waits = namedWaits(table, table.waits({ on: "socket:pair" }));
      const running = child.exitCode === null && child.signalCode === null;
      const found = waits.length === 1 && waits[0].stack[0].name.includes("wait_for_an_answer_that_never_comes");
      return running && found ? [] : ["a program that is still stuck can't be read"];
    } finally {
      table.close();
    }
  } finally {
    child.kill("SIGKILL");
  }
}

async function selftest() {
  const work = mkdtempSync(join(tmpdir(), "ardia-tripwire-"));
  try {
    const library = build(join(work, RECORDER));
    const program = join(work, "selftest");
    const compiled = spawnSync("cc", ["-O1", "-g", "-o", program, "selftest.c", ...thisSystem().libraries], { cwd: source, stdio: ["ignore", "inherit", "inherit"] });
    if (compiled.status !== 0) throw new Error("compiling the selftest failed");
    const libraries = ["first_site", "second_site"].map((site) => {
      const path = join(work, `${site}.so`);
      const made = spawnSync("cc", ["-O1", "-g", "-fPIC", "-shared", `-DSITE=${site}`, "-o", path, "selftest_library.c"], { cwd: source, stdio: ["ignore", "inherit", "inherit"] });
      if (made.status !== 0) throw new Error("compiling the selftest's library failed");
      return path;
    });
    const folder = join(work, "out");
    mkdirSync(folder);
    const done = spawnSync(program, [join(work, "probe"), ...libraries], { env: recorderEnv(library, folder), encoding: "utf8" });
    if (done.status !== 0) throw new Error(`the selftest ended ${done.status ?? done.signal}: ${done.stderr}`);
    const [path] = recordings(folder);
    if (!path) throw new Error("the selftest recorded nothing");
    const table = readTripwire(path);
    const waits = namedWaits(table, table.waits());
    const problems = selftestProblems(waits, done.stdout.trim().split(" ").map(Number));
    const used = new Set(waits.flatMap((wait) => wait.frames.map(({ module }) => module)));
    if (table.modules().some((_, index) => !used.has(index))) problems.push("a library no stack uses takes up room in the recording");
    problems.push(...orderProblems(table, waits));
    problems.push(...(await stuckProblems(library, program, folder)));
    for (const wait of waits) console.log(`${wait.kind} ${wait.call} ${wait.target} x${wait.count}: ${wait.stack.slice(0, 4).map(({ name }) => name).join(" < ")}`);
    if (problems.length) throw new Error(problems.join("\n"));
    console.log(`PASS  ${waits.length} kinds of wait seen, in order, with their stacks, and a stuck program read while it was stuck`);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

export function testBinaries(manifest) {
  return [...new Set([...manifest.executables.map((row) => row[2]), ...manifest.standard.map((row) => row[3])])].sort();
}

function tool(command, args) {
  const done = spawnSync(command, args, { encoding: "utf8" });
  if (done.status !== 0) throw new Error(`${command} failed: ${done.error?.message ?? done.stderr}`);
  return done.stdout;
}

function keepSymbols({ manifest, target, out }) {
  const binaries = testBinaries(JSON.parse(readFileSync(manifest, "utf8")));
  for (const binary of binaries) {
    const path = join(target, binary);
    const id = /Build ID: ([0-9a-f]+)/.exec(tool("readelf", ["-n", path]))?.[1];
    if (!id) throw new Error(`${path} has no build ID, so its stacks could never be named`);
    const folder = join(out, ".build-id", id.slice(0, 2));
    mkdirSync(folder, { recursive: true });
    tool("objcopy", ["--only-keep-debug", path, join(folder, `${id.slice(2)}.debug`)]);
  }
  console.log(`kept the names of ${binaries.length} test binaries in ${out}`);
}

function runCommand({ out, program, allThreads, command }) {
  mkdirSync(out, { recursive: true });
  const library = build(join(out, RECORDER));
  const done = spawnSync(command[0], command.slice(1), { stdio: "inherit", env: recorderEnv(library, out, { program, allThreads }) });
  if (done.error) throw done.error;
  return done.status ?? 1;
}

export function group(waits) {
  const groups = new Map();
  for (const wait of waits) {
    const stack = wait.stack.map(({ name, guessed }) => (guessed ? `~${name}` : name));
    const key = JSON.stringify([serviceOf(wait), wait.kind, wait.call, whyLeftOut(wait) ?? "", stack, wait.stack.map(({ module }) => module)]);
    const held = groups.get(key) ?? { service: serviceOf(wait), kind: wait.kind, call: wait.call, count: 0, nanos: 0, longest: 0, first: Infinity, targets: [], stack, modules: wait.stack.map(({ module }) => module) };
    held.count += wait.count;
    held.nanos += wait.nanos ?? 0;
    held.longest = Math.max(held.longest, wait.longest ?? 0);
    held.first = Math.min(held.first, wait.first ?? Infinity);
    if (held.targets.length < 5 && !held.targets.includes(wait.target)) held.targets.push(wait.target);
    groups.set(key, held);
  }
  return [...groups.values()].sort((a, b) => b.count - a.count);
}

function report({ out, symbols, program, under, top, json }) {
  const namer = new Namer(symbols);
  const all = [];
  const libraries = [];
  for (const path of recordings(out)) {
    const table = readTripwire(path);
    try {
      if (program && table.program.split("/").pop() !== program) continue;
      if (under && !table.program.includes(under)) continue;
      if (table.dropped()) throw new Error(`${path} was full and lost ${table.dropped()} waits`);
      const waits = namedWaits(table, table.entries(), namer);
      console.log(`${path}: ${table.mark()} waits, ${waits.length} different`);
      all.push(...waits);
      libraries.push(...table.modules().map(({ path: file }) => file), ...waits.filter(({ kind }) => kind === "library").map(({ target }) => target));
    } finally {
      table.close();
    }
  }
  for (const [name, id] of namer.withoutSymbols) {
    console.log(`::warning::${name} (build ID ${id}) has no symbols here, so its frames stay unnamed and the event loop can't be told apart. The browser's are in its engine's release (ArdiaCore-…-symbols.tar.xz), Ardia's own library's in the app's (Ardia-…-symbols.tar.xz)`);
  }
  const groups = group(all);
  console.log(`graphics libraries: ${graphicsLibraries(libraries).join(", ") || "none"}`);
  console.log(`by service: ${JSON.stringify(countByService(all))}`);
  if (json) writeFileSync(json, `${groups.map((one) => JSON.stringify(one)).join("\n")}\n`);
  for (const one of groups.slice(0, top)) console.log(`${one.count}\t${one.service}\t${one.kind}\t${one.call}\t${one.targets[0] ?? ""}\t${one.stack.slice(0, 8).join(" < ")}`);
}

function compare({ files }) {
  const runs = files.map(readReport);
  const lists = runs.map(listOf);
  const reasons = new Set(runs.flat().map(whyLeftOut).filter(Boolean));
  for (const reason of [...reasons].sort()) console.log(`left out: ${reason}`);
  const { always, sometimes } = compareRuns(lists);
  console.log(`${always.length} lines in all ${files.length} runs, ${sometimes.length} in only some`);
  for (const { line, counts } of sometimes) console.log(`${counts.join(" ")}\t${line}`);
  return sometimes.length ? 1 : 0;
}

const readReport = (file) => readFileSync(file, "utf8").split("\n").filter(Boolean).map(fromReport);

export function timesOf(waits) {
  const lines = new Map();
  for (const wait of waits) {
    if (isIdle(wait)) continue;
    const line = `${whyLeftOut(wait) ? "(not checked) " : ""}${lineOf(wait)}`;
    const held = lines.get(line) ?? { line, count: 0, nanos: 0, longest: 0, first: Infinity };
    held.count += wait.count;
    held.nanos += wait.nanos;
    held.longest = Math.max(held.longest, wait.longest);
    held.first = Math.min(held.first, wait.first);
    lines.set(line, held);
  }
  return [...lines.values()].sort((a, b) => b.nanos - a.nanos);
}

function printTimes({ files: [file], top }) {
  console.log("total ms\tlongest ms\tcount\tfirst at s\twait");
  for (const { line, count, nanos, longest, first } of timesOf(readReport(file)).slice(0, top)) {
    console.log(`${(nanos / 1e6).toFixed(2)}\t${(longest / 1e6).toFixed(2)}\t${count}\t${(first / 1e9).toFixed(2)}\t${line}`);
  }
}

export function countAt(waits, texts) {
  const under = ({ stack }) => texts.every((text) => stack.some(({ name, guessed }) => !guessed && name.includes(text)));
  return waits.filter(under).reduce((sum, { count }) => sum + count, 0);
}

function writeBaseline({ files, baseline }) {
  const lists = files.map((file) => recorded(file, listOf(readReport(file))));
  const { lines, differing } = agreedLines(lists);
  for (const { line, counts } of differing) console.log(`DIFFERS  ${counts.join(" ")}\t${line}`);
  if (differing.length) return 1;
  writeFileSync(baseline, `${lines.join("\n")}\n`);
  console.log(`wrote ${lines.length} lines to ${baseline}`);
  return 0;
}

function recorded(file, list) {
  if (list.size === 0) throw new Error(`${file} lists no waits at all, so nothing was recorded`);
  return list;
}

function check({ files, baseline, write }) {
  if (write) return writeBaseline({ files, baseline });
  const [file] = files;
  const waits = readReport(file);
  const list = recorded(file, listOf(waits));
  const { added, gone, unseen } = checkBaseline(readBaseline(readFileSync(baseline, "utf8")), list);
  for (const line of added) {
    const example = waits.find((wait) => listOf([wait]).has(line));
    console.log(`NEW   the main thread now waits here: ${line}\n      ${example.call} ${example.target}\n      ${example.stack.slice(0, 12).map(({ name }) => name).join("\n      < ")}`);
  }
  for (const line of gone) console.log(`GONE  take this line out of ${baseline}: ${line}`);
  console.log(`${list.size} kinds of wait, ${added.length} new, ${gone.length} gone, ${unseen.length} waits for our own threads not seen this time`);
  return added.length || gone.length ? 1 : 0;
}

export function graphicsLibraries(paths) {
  const names = paths.map((path) => path.split("/").pop()).filter((name) => /^lib(EGL|GLX?|GLES|OpenGL|vulkan|gallium|drm|gbm|va|vdpau)[-_.\w]*\.so|^lib.*_mesa/i.test(name));
  return [...new Set(names)].sort();
}

export function fromReport(row) {
  const { targets, stack, modules = [], ...rest } = JSON.parse(row);
  const wait = { ...rest, target: targets[0] ?? "", stack: stack.map((name, index) => ({ name: name.replace(/^~/, ""), module: modules[index], guessed: name.startsWith("~") })) };
  return { ...wait, kind: kindOf(wait) };
}

export function parseArgs(argv) {
  const [action, ...rest] = argv;
  const options = { action, at: [], files: [], symbols: [], top: 40, allThreads: false, command: [] };
  const valued = { "--baseline": "baseline", "--manifest": "manifest", "--target": "target", "--out": "out", "--program": "program", "--json": "json", "--under": "under", "--top": "top" };
  for (let index = 0; index < rest.length; index += 1) {
    const arg = rest[index];
    if (arg === "--") {
      options.command = rest.slice(index + 1);
      break;
    }
    if (arg === "--all-threads") options.allThreads = true;
    else if (arg === "--write") options.write = true;
    else if (arg === "--symbols" || arg === "--at" || valued[arg]) {
      const value = rest[(index += 1)];
      if (value === undefined) throw new UsageError(`${arg} needs a value`);
      if (arg === "--symbols") options.symbols.push(value);
      else if (arg === "--at") options.at.push(value);
      else options[valued[arg]] = arg === "--top" ? Number(value) : value;
    } else if (["compare", "check", "count", "times", "unwatched"].includes(action) && !arg.startsWith("-")) options.files.push(arg);
    else throw new UsageError(`unknown option ${arg}`);
  }
  if (!["build", "selftest", "unwatched", "symbols", "run", "report", "compare", "check", "count", "times"].includes(action)) throw new UsageError("choose build, selftest, unwatched, symbols, run, report, compare, check, count or times");
  if (action === "compare" && options.files.length < 2) throw new UsageError("compare needs two files or more");
  if (action === "unwatched" && !options.files.length) throw new UsageError("unwatched needs a library");
  if (action === "times" && options.files.length !== 1) throw new UsageError("times needs one file");
  if (action === "count" && !(options.at.length && options.files.length)) throw new UsageError("count needs --at and a file");
  if (action === "check" && !(options.baseline && (options.write ? options.files.length : options.files.length === 1))) throw new UsageError("check needs --baseline and one file, or --write and one or more");
  if (!["selftest", "unwatched", "compare", "check", "count", "times"].includes(action) && !options.out) throw new UsageError(`${action} needs --out`);
  if (action === "symbols" && !(options.manifest && options.target)) throw new UsageError("symbols needs --manifest and --target");
  if (action === "run" && options.command.length === 0) throw new UsageError("run needs -- and a command");
  return options;
}

async function main(argv) {
  const own = argv.includes("--") ? argv.slice(0, argv.indexOf("--")) : argv;
  if (own.includes("--help") || own.includes("-h")) {
    const lines = readFileSync(fileURLToPath(import.meta.url), "utf8").split("\n").slice(1);
    console.log(lines.slice(0, lines.findIndex((line) => !line.startsWith("//"))).map((line) => line.replace(/^\/\/ ?/, "")).join("\n"));
    return 0;
  }
  const options = parseArgs(argv);
  if (options.action === "build") build(options.out);
  else if (options.action === "selftest") await selftest();
  else if (options.action === "symbols") keepSymbols(options);
  else if (options.action === "unwatched") return printUnwatched(options);
  else if (options.action === "compare") return compare(options);
  else if (options.action === "check") return check(options);
  else if (options.action === "times") printTimes(options);
  else if (options.action === "count") {
    for (const file of options.files) console.log(`${countAt(readReport(file), options.at)}\t${file}`);
  }
  else if (options.action === "run") return runCommand(options);
  else report(options);
  return 0;
}

if (process.argv[1] && existsSync(process.argv[1]) && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))) {
  try {
    process.exitCode = await main(process.argv.slice(2));
  } catch (error) {
    console.error(`tripwire: ${error.message}`);
    process.exitCode = error instanceof UsageError ? 64 : 1;
  }
}
