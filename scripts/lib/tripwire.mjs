import { spawnSync } from "node:child_process";
import { closeSync, existsSync, fstatSync, openSync, readdirSync, readSync } from "node:fs";
import { join } from "node:path";

const MAGIC = 0x3330455249575254n;
const HEADER_BYTES = 312;
const UNKNOWN_MODULE = 0xffff;
export const RECORDER = "libtripwire.so";

export const KINDS = [
  "none",
  "file",
  "flush",
  "socket",
  "pipe",
  "process",
  "condition",
  "semaphore",
  "join",
  "lock",
  "sleep",
  "poll",
  "dns",
  "message",
  "library",
];

const text = (bytes, start, room) => {
  const end = bytes.indexOf(0, start);
  return bytes.toString("utf8", start, end === -1 || end > start + room ? start + room : end);
};

class Table {
  constructor(path) {
    this.path = path;
    this.fd = openSync(path, "r");
    const header = this.bytes(0, HEADER_BYTES);
    if (header.readBigUInt64LE(0) !== MAGIC) {
      this.close();
      throw new Error(`${path} is not a tripwire recording, or its recorder is another version`);
    }
    this.headerBytes = header.readUInt32LE(8);
    this.moduleBytes = header.readUInt32LE(12);
    this.entryBytes = header.readUInt32LE(16);
    this.maxModules = header.readUInt32LE(20);
    this.maxEntries = header.readUInt32LE(24);
    this.maxJournal = header.readUInt32LE(32);
    this.pid = Number(header.readBigUInt64LE(64));
    this.allThreads = header.readBigUInt64LE(72) === 1n;
    this.program = text(header, 80, 232);
    this.entriesAt = this.headerBytes + this.moduleBytes * this.maxModules;
    this.journalAt = this.entriesAt + this.entryBytes * this.maxEntries;
    const expected = this.journalAt + 8 * this.maxJournal;
    if (fstatSync(this.fd).size < expected) {
      this.close();
      throw new Error(`${path} is cut short: ${expected} bytes expected`);
    }
  }

  bytes(at, length) {
    const into = Buffer.alloc(length);
    let filled = 0;
    while (filled < length) {
      const got = readSync(this.fd, into, filled, length - filled, at + filled);
      if (got === 0) throw new Error(`${this.path} ended at ${at + filled}`);
      filled += got;
    }
    return into;
  }

  close() {
    closeSync(this.fd);
  }

  mark() {
    return Number(this.bytes(56, 8).readBigUInt64LE(0));
  }

  dropped() {
    return Number(this.bytes(48, 8).readBigUInt64LE(0));
  }

  modules() {
    const count = this.bytes(40, 4).readUInt32LE(0);
    const all = this.bytes(this.headerBytes, count * this.moduleBytes);
    return Array.from({ length: count }, (_, index) => {
      const at = index * this.moduleBytes;
      const idLength = all.readUInt32LE(at + 24);
      return { path: text(all, at + 48, 232), buildId: all.toString("hex", at + 28, at + 28 + idLength) };
    });
  }

  entry(slot) {
    return this.decode(this.bytes(this.entriesAt + slot * this.entryBytes, this.entryBytes));
  }

  decode(raw) {
    const depth = raw.readUInt32LE(20);
    return {
      kind: KINDS[raw.readUInt32LE(16)] ?? "unknown",
      nanos: Number(raw.readBigUInt64LE(32)),
      longest: Number(raw.readBigUInt64LE(40)),
      first: Number(raw.readBigUInt64LE(48)),
      call: text(raw, 56, 32),
      target: text(raw, 88, 120),
      count: Number(raw.readBigUInt64LE(8)),
      unwound: raw.readUInt32LE(24),
      frames: Array.from({ length: depth }, (_, index) => {
        const packed = raw.readBigUInt64LE(208 + index * 8);
        return { module: Number(packed >> 48n), offset: Number(packed & 0xffffffffffffn) };
      }),
    };
  }

  entries() {
    const found = [];
    for (let slot = 0; slot < this.maxEntries; slot += 1) {
      const raw = this.bytes(this.entriesAt + slot * this.entryBytes, this.entryBytes);
      if (raw.readBigUInt64LE(0) !== 0n) found.push(this.decode(raw));
    }
    return found;
  }

  steps(from, to) {
    if (!(from >= 0 && to >= from && to <= this.mark())) throw new Error(`no such points in ${this.path}: ${from} to ${to}`);
    if (this.mark() - from > this.maxJournal) {
      throw new Error(`${this.path} only holds the last ${this.maxJournal} waits, so the ones from ${from} are gone`);
    }
    const found = [];
    for (let at = from; at < to; at += 1) {
      const raw = this.bytes(this.journalAt + (at % this.maxJournal) * 8, 8);
      found.push({ slot: raw.readUInt32LE(0), thread: raw.readUInt32LE(4) });
    }
    return found;
  }

  waits({ from = 0, to = this.mark(), on, kind, thread = this.allThreads ? undefined : this.pid } = {}) {
    if (this.dropped() > 0) throw new Error(`${this.path} was full and lost ${this.dropped()} waits`);
    const counts = new Map();
    for (const step of this.steps(from, to)) {
      if (thread !== undefined && step.thread !== thread) continue;
      counts.set(step.slot, (counts.get(step.slot) ?? 0) + 1);
    }
    return [...counts]
      .map(([slot, count]) => ({ ...this.entry(slot), slot, count }))
      .filter((wait) => (on === undefined || wait.target.includes(on)) && (kind === undefined || wait.kind === kind));
  }
}

export const readTripwire = (path) => new Table(path);

export function recordings(folder) {
  return readdirSync(folder)
    .filter((name) => name.endsWith(".tripwire"))
    .sort()
    .map((name) => join(folder, name));
}

export function openTripwire(folder, pid) {
  const path = recordings(folder).find((one) => one.slice(folder.length).replace(/^\/+/, "").startsWith(`${pid}-`));
  if (!path) throw new Error(`process ${pid} recorded nothing in ${folder}: is the recorder in its LD_PRELOAD?`);
  return new Table(path);
}

function run(command, args, input) {
  const done = spawnSync(command, args, { input, encoding: "utf8", maxBuffer: 2 ** 30 });
  if (done.error) throw new Error(`${command}: ${done.error.message}`);
  if (done.status !== 0) throw new Error(`${command} failed (${done.status}): ${done.stderr.trim().slice(0, 500)}`);
  return done.stdout;
}

function symbolFile(module, symbols) {
  const relative = join(".build-id", module.buildId.slice(0, 2), `${module.buildId.slice(2)}.debug`);
  for (const root of module.buildId ? symbols : []) {
    for (const folder of [root, ...readdirSync(root).map((name) => join(root, name))]) {
      const candidate = join(folder, relative);
      if (existsSync(candidate)) return candidate;
    }
  }
  return module.path.startsWith("/") && existsSync(module.path) ? module.path : null;
}

export function nearestSymbols(listing, offsets) {
  const wanted = [...new Set(offsets)].sort((a, b) => a - b);
  const names = new Map();
  let at = 0;
  let held = "";
  for (const line of listing.split("\n")) {
    const found = /^([0-9a-f]+) [tTwWiuV] (.+)$/.exec(line);
    if (!found) continue;
    const start = Number.parseInt(found[1], 16);
    while (at < wanted.length && wanted[at] < start) names.set(wanted[at++], held);
    if (at === wanted.length) break;
    held = found[2];
  }
  while (at < wanted.length) names.set(wanted[at++], held);
  return names;
}

export const plainName = (name) => name.replace(/::h[0-9a-f]{16}$/, "").replace(/\[[0-9a-f]{12,16}\]/g, "");

const OURS = /\/(ardia|chrome|libardia_app[^/]*)$/;

export class Namer {
  constructor(symbols = [], tools = { nm: "nm", filter: "c++filt" }) {
    this.symbols = symbols;
    this.tools = tools;
    this.known = new Map();
    this.withoutSymbols = new Map();
  }

  learn(modules, entries) {
    const wanted = new Map();
    for (const { frames } of entries) {
      for (const { module, offset } of frames) {
        if (module === UNKNOWN_MODULE) continue;
        if (!wanted.has(module)) wanted.set(module, new Set());
        wanted.get(module).add(offset - 1);
      }
    }
    for (const [index, offsets] of wanted) {
      const module = modules[index];
      const key = module.buildId || module.path;
      const known = this.known.get(key) ?? new Map();
      this.known.set(key, known);
      const missing = [...offsets].filter((offset) => !known.has(offset));
      if (!missing.length) continue;
      const file = symbolFile(module, this.symbols);
      if (!file) {
        if (OURS.test(module.path)) this.withoutSymbols.set(module.path.split("/").pop(), module.buildId);
        continue;
      }
      let found = nearestSymbols(run(this.tools.nm, ["-n", "--defined-only", file]), missing);
      const stripped = [...found.values()].every((name) => !name);
      if (stripped && OURS.test(module.path)) {
        this.withoutSymbols.set(module.path.split("/").pop(), module.buildId);
        continue;
      }
      if (stripped) found = nearestSymbols(run(this.tools.nm, ["-D", "-n", "--defined-only", file]), missing);
      const mangled = [...new Set([...found.values()].filter(Boolean))];
      const readable = mangled.length ? run(this.tools.filter, [], `${mangled.join("\n")}\n`).split("\n") : [];
      const plain = new Map(mangled.map((name, at) => [name, plainName(readable[at] ?? name)]));
      for (const [offset, name] of found) known.set(offset, plain.get(name) ?? "");
    }
  }

  name(modules, { module, offset }) {
    if (module === UNKNOWN_MODULE) return "?";
    const { path, buildId } = modules[module];
    const name = this.known.get(buildId || path)?.get(offset - 1);
    return name || `${path.split("/").pop()}+0x${offset.toString(16)}`;
  }
}

const mutex = /Mutex|RwLock|lock_slow|lock_contended|LockImpl|g_mutex|g_rec_mutex|g_rw_lock|lll_lock|g_thread_yield/;

export function kindOf({ kind, call, stack }) {
  return kind === "lock" && call === "futex" && !mutex.test(stack[0]?.name ?? "") ? "condition" : kind;
}

export function namedWaits(table, waits, namer = new Namer()) {
  const modules = table.modules();
  namer.learn(modules, waits);
  const moduleName = ({ module }) => (module === UNKNOWN_MODULE ? "?" : modules[module].path.split("/").pop());
  return waits.map((wait) => {
    const own = wait.frames.findIndex((frame) => moduleName(frame) !== RECORDER);
    const stack = wait.frames
      .map((frame, index) => ({ name: namer.name(modules, frame), module: moduleName(frame), guessed: index >= wait.unwound }))
      .slice(own === -1 ? 0 : own)
      .filter(({ module }) => module !== RECORDER);
    return { ...wait, stack, kind: kindOf({ ...wait, stack }) };
  });
}
