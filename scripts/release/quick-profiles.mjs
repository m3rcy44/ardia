#!/usr/bin/env node
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import { homedir, tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const USAGE = `usage: node scripts/release/quick-profiles.mjs <candidate Ardia.app> <0.2.52 Ardia.app> [--rounds N]

Checks by hand, before a stable release, that opening and closing new profiles quickly never leaves pages blank (#13090).

Each round starts a hidden copy on a new, empty data folder, makes four profiles, opens a window in each and closes it
at once, then opens a page in three profiles. It quits, starts again on the same data and repeats that. 0.2.52 is the
control: it has the bug, so it must hang. If it doesn't, a clean candidate proves nothing.

Needs a Mac with Apple silicon and somebody signed in at its screen. Takes about 3 minutes: 2 rounds on the control,
then 10 on the candidate, or longer when the candidate hangs. It never uses a real profile or the keychain, sends no
usage data, and deletes only the folders it made.

The last line is the result:
  PASSED          no page stuck or slower than 5 s, and the control hung                  exit 0
  FAILED          a page was stuck for 25 s or took 5 s or more: don't release            exit 1
  PROVES NOTHING  the control didn't hang, or a round broke: run it again                 exit 2

#13101 lets a page go after 10 s, so a page that slow fails too: only the time limit helped it.`;

export const STUCK_MS = 25_000;
export const SLOW_MS = 5_000;
const PROFILES = 4;
const PAGES = 6;
const CONTROL_ROUNDS = 2;
const SHARING_OFF = { sharing: false, installId: null, decidedAt: 1, askDoneAt: 1 };
const LIMIT_LINE = "content scripts still not ready";
const LET_GO_LINE = "profile gone";
const PLUGINS = fileURLToPath(new URL("../../apps/browser/official-plugins.json", import.meta.url));
const COMMAND_ARTIFACT = "macos-arm64-standalone";

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

export function parseArgs(argv) {
  const apps = [];
  let rounds = 10;
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === "-h" || argv[i] === "--help") return { help: true };
    if (argv[i] === "--rounds") {
      rounds = Number(argv[(i += 1)]);
      if (!Number.isInteger(rounds) || rounds < 1) throw new Error("--rounds needs a whole number above 0");
    } else if (argv[i].startsWith("-")) throw new Error(`unknown option ${argv[i]}`);
    else apps.push(resolve(argv[i]));
  }
  if (apps.length !== 2) throw new Error("name the candidate and 0.2.52, the control");
  if (apps[0] === apps[1]) throw new Error("the candidate and the control are the same app");
  return { candidate: apps[0], control: apps[1], rounds };
}

export function ownFolders() {
  const made = new Set();
  return {
    make(prefix) {
      const folder = mkdtempSync(prefix);
      made.add(folder);
      return folder;
    },
    remove(folder) {
      if (!made.has(folder)) throw new Error(`${folder} isn't a folder this check made`);
      rmSync(folder, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
      made.delete(folder);
    },
    removeAll() {
      for (const folder of [...made]) this.remove(folder);
    },
  };
}

export function verdict({ candidate, control, rounds }) {
  const pages = candidate.flatMap((row) => row.pages.map((page) => ({ ...page, round: row.round })));
  const named = (page) => `round ${page.round}, ${page.name}`;
  const failures = [
    ...pages.filter((page) => page.ms === null).map((page) => `${named(page)}: stuck`),
    ...pages.filter((page) => page.ms !== null && page.ms >= SLOW_MS).map((page) => `${named(page)}: ${page.ms} ms`),
    ...candidate.filter((row) => row.limitLetGo).map((row) => `round ${row.round}: the time limit let pages go`),
  ];
  if (failures.length > 0) return { result: "FAILED", exit: 1, reasons: failures };
  const gaps = [...control, ...candidate].filter((row) => row.error).map((row) => `${row.app}, round ${row.round}: ${row.error}`);
  if (candidate.length !== rounds || pages.length !== rounds * PAGES) gaps.push(`${pages.length} of ${rounds * PAGES} pages were checked`);
  if (!control.some((row) => row.pages.some((page) => page.ms === null))) gaps.push("the control didn't hang");
  if (candidate.filter((row) => row.letGoEarly).length * 2 < rounds) gaps.push("the candidate rarely let a profile go early, which is what sets off the hang");
  if (gaps.length > 0) return { result: "PROVES NOTHING", exit: 2, reasons: gaps };
  return { result: "PASSED", exit: 0, reasons: [] };
}

async function pageServer() {
  const waiting = new Map();
  const server = http.createServer((request, response) => {
    const { pathname, searchParams } = new URL(request.url, "http://127.0.0.1");
    const id = searchParams.get("id");
    if (pathname === "/shown") {
      waiting.get(id)?.();
      response.writeHead(204).end();
    } else if (pathname === "/page") {
      response.writeHead(200, { "content-type": "text/html", "cache-control": "no-store" });
      response.end(`<!doctype html><title>${id}</title><script>fetch("/shown?id=${id}", { method: "POST" })</script>`);
    } else response.writeHead(404).end();
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  let last = 0;
  const address = (id) => `http://127.0.0.1:${server.address().port}/page?id=${id}`;
  return {
    unwatched: () => address("unwatched"),
    async time(open) {
      const id = String((last += 1));
      const shown = new Promise((done) => waiting.set(id, () => done(true)));
      const from = performance.now();
      await open(address(id));
      const inTime = await Promise.race([shown, sleep(STUCK_MS - (performance.now() - from)).then(() => false)]);
      waiting.delete(id);
      return inTime ? Math.round(performance.now() - from) : null;
    },
    close() {
      server.close();
      server.closeAllConnections();
    },
  };
}

async function signedCommand(folder) {
  const cli = JSON.parse(readFileSync(PLUGINS, "utf8")).plugins.find((plugin) => plugin.name === "cli");
  const { file, sha256 } = cli.artifacts[COMMAND_ARTIFACT];
  const reply = await fetch(`${cli.release}/${file}`, { signal: AbortSignal.timeout(120_000) });
  if (!reply.ok) throw new Error(`the ardia command didn't download: HTTP ${reply.status}`);
  const bytes = Buffer.from(await reply.arrayBuffer());
  if (createHash("sha256").update(bytes).digest("hex") !== sha256) throw new Error("the ardia command isn't the one official-plugins.json pins");
  const archive = join(folder, file);
  writeFileSync(archive, bytes);
  const unpacked = spawnSync("tar", ["-xzf", archive, "-C", folder], { encoding: "utf8" });
  const command = join(folder, `ardia-cli-${cli.version}`, "bin", "ardia");
  if (unpacked.status !== 0 || !existsSync(command)) throw new Error(`the ardia command didn't unpack: ${unpacked.stderr}`);
  return command;
}

export function commandEnv(home) {
  return { PATH: "/usr/bin:/bin:/usr/sbin:/sbin", HOME: home, TMPDIR: home, DO_NOT_TRACK: "1", ARDIA_TELEMETRY: "0" };
}

export function seed(data) {
  const profile = { id: "default", name: "Personal", color: "blue", icon: null, createdAt: 1 };
  const window = { id: "w1", profileId: "default", incognito: false, sidebarOpen: true, frame: [80, 80, 1080, 720], createdAt: 1, tabIds: [], activeTabIds: {} };
  const settings = {
    defaultProfileId: "default",
    onboardingCompleted: true,
    cliControl: true,
    restoreSession: true,
    warnBeforeQuitting: false,
    warnBeforeClosingWindow: false,
    warnBeforeClosingLastTab: false,
  };
  const empty = Object.fromEntries(["tabs", "groups", "splits", "closedTabs", "closedWindows", "closedGroups", "cleanedTabs"].map((name) => [name, []]));
  const session = { version: 2, profiles: { default: profile }, profileOrder: ["default"], windows: [window], windowOrder: ["w1"], focusedWindowId: "w1", ...empty, settings };
  writeFileSync(join(data, "session.json"), JSON.stringify(session));
  writeFileSync(join(data, "telemetry.json"), JSON.stringify(SHARING_OFF), { mode: 0o600 });
}

function caller(command, data, home) {
  return (method, params = {}, seconds = 20) =>
    new Promise((done, fail) => {
      const child = spawn(command, ["call", method, "--params", JSON.stringify(params), "--json", "--timeout", String(seconds), "--data-dir", data], { detached: true, env: commandEnv(home), stdio: ["ignore", "pipe", "pipe"] });
      let out = "";
      let problem = "";
      child.stdout.on("data", (chunk) => (out += chunk));
      child.stderr.on("data", (chunk) => (problem += chunk));
      child.on("error", fail);
      child.on("close", (code) => {
        if (code !== 0) return fail(new Error(`${method}: ${(problem || out).trim().slice(0, 300)}`));
        try {
          done(out.trim() ? JSON.parse(out) : null);
        } catch {
          fail(new Error(`${method} answered something that isn't JSON`));
        }
      });
    });
}

function stopLeftover(app, data) {
  const lock = join(data, "ardia.lock");
  const pid = existsSync(lock) ? Number(readFileSync(lock, "utf8").trim()) : 0;
  if (!Number.isInteger(pid) || pid <= 1) return;
  const running = spawnSync("ps", ["-p", String(pid), "-o", "command="], { encoding: "utf8" }).stdout.trim();
  if (running.startsWith(`${app}/`)) process.kill(pid, "SIGKILL");
}

async function start({ app, data, home, log, command, running }) {
  if (running.over) throw new Error("interrupted");
  writeFileSync(log, "");
  const env = { ARDIA_BACKGROUND: "1", ARDIA_DATA_DIR: data, ARDIA_DISABLE_UPDATE_PREWARM: "1", RUST_LOG: "info" };
  const passed = Object.entries(env).flatMap(([name, value]) => ["--env", `${name}=${value}`]);
  const opened = spawn("/usr/bin/open", ["-g", "-n", "-W", "--stdout", log, "--stderr", log, ...passed, app], { detached: true, stdio: "ignore" });
  let ended = false;
  opened.on("close", () => (ended = true));
  const call = caller(command, data, home);
  const stop = async () => {
    for (const until = performance.now() + 30_000; performance.now() < until && !ended; await sleep(250)) await call("quit", {}, 5).catch(() => {});
    if (!ended) stopLeftover(app, data);
  };
  running.stop = stop;
  let problem = "no answer";
  for (const until = performance.now() + 60_000; performance.now() < until && !ended; await sleep(250)) {
    if (!existsSync(join(data, "ArdiaControl.sock"))) continue;
    try {
      const status = await call("status", {}, 5);
      if (status.started) return { call, stop, version: status.version };
    } catch (error) {
      problem = error.message;
    }
  }
  await stop();
  throw new Error(`the app didn't start: ${problem}`);
}

async function openAndCloseAtOnce(call, profiles, server) {
  for (const [i, profile] of profiles.entries()) {
    const page = i % 2 === 1 ? { url: server.unwatched() } : {};
    const window = await call("windows.create", { profile, ...page });
    await call("windows.close", { window: window.id });
  }
  await sleep(1500);
}

async function round({ app, name, number, command, folders, server, running }) {
  const base = folders.make(join(homedir(), ".ardia-qp-"));
  const data = join(base, "d");
  const home = join(base, "h");
  const row = { app: name, round: number, pages: [], limitLetGo: false, letGoEarly: false };
  for (const folder of [data, home]) mkdirSync(folder, { mode: 0o700 });
  seed(data);
  try {
    const profiles = [];
    for (const when of ["first start", "after a restart"]) {
      const log = join(base, `${when}.log`);
      const copy = await start({ app, data, home, log, command, running });
      row.version = copy.version;
      try {
        if (profiles.length === 0) for (let i = 0; i < PROFILES; i += 1) profiles.push((await copy.call("profiles.create", { name: `P${i}` })).id);
        await openAndCloseAtOnce(copy.call, profiles, server);
        const opened = ["default", profiles[0], profiles[1]].map((profile) => server.time((url) => copy.call("windows.create", { profile, url })));
        const times = await Promise.all(opened);
        times.forEach((ms, i) => row.pages.push({ name: `${when}, page ${i + 1}`, ms }));
      } finally {
        await copy.stop();
        running.stop = null;
        const text = readFileSync(log, "utf8");
        row.limitLetGo ||= text.includes(LIMIT_LINE);
        row.letGoEarly ||= text.includes(LET_GO_LINE);
      }
    }
  } catch (error) {
    row.error = error.message;
  }
  folders.remove(base);
  const times = row.pages.map((page) => page.ms ?? "stuck").join(" ");
  console.log(`${name} ${row.version ?? "?"}, round ${number}: ${times}${row.error ? ` (${row.error})` : ""}`);
  return row;
}

async function main() {
  const options = parseArgs(process.argv.slice(2));
  if (options.help) {
    console.log(USAGE);
    return 0;
  }
  if (process.platform !== "darwin" || process.arch !== "arm64") throw new Error("this check needs a Mac with Apple silicon");
  const apps = { control: realpathSync(options.control), candidate: realpathSync(options.candidate) };
  for (const app of Object.values(apps)) {
    if (spawnSync("codesign", ["--verify", "--deep", app]).status !== 0) throw new Error(`${app} isn't a signed app`);
  }
  const folders = ownFolders();
  const server = await pageServer();
  const running = { stop: null, over: false };
  const interrupted = async () => {
    running.over = true;
    await running.stop?.();
    folders.removeAll();
    process.exit(130);
  };
  process.once("SIGINT", interrupted).once("SIGTERM", interrupted);
  try {
    const command = await signedCommand(folders.make(join(tmpdir(), "ardia-qp-")));
    const rows = { control: [], candidate: [] };
    for (const [name, count] of [["control", CONTROL_ROUNDS], ["candidate", options.rounds]]) {
      for (let number = 1; number <= count; number += 1) rows[name].push(await round({ app: apps[name], name, number, command, folders, server, running }));
    }
    const { result, exit, reasons } = verdict({ ...rows, rounds: options.rounds });
    for (const reason of reasons) console.log(`  ${reason}`);
    console.log(result);
    return exit;
  } finally {
    server.close();
    folders.removeAll();
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href) {
  main().then(
    (code) => (process.exitCode = code),
    (error) => {
      console.error(`${error.message}\nPROVES NOTHING`);
      process.exitCode = 2;
    },
  );
}
