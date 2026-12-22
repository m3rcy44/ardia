#!/usr/bin/env node
import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { connect } from "node:net";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { INJECTION_ENTITLEMENTS, prepareApp } from "../../../../scripts/lib/app-copy.mjs";
import { binaryOf, binaryPids, sleep } from "../../../../scripts/lib/instance.mjs";
import { filmEnv } from "./film-env.mjs";
import { serveStandIns } from "./stand-ins.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const scratch = process.env.FIXES_SCRATCH ?? join(process.env.HOME, "ardia-scratch/video-fixes");
const dataRoot = process.env.FIXES_DATA ?? join(process.env.HOME, "fx");
const sitesPort = Number(process.env.FIXES_SITES_PORT ?? 47391);
const builds = { before: process.env.BEFORE_APP ?? join(scratch, "before/Ardia.app"), after: process.env.AFTER_APP ?? join(scratch, "after/Ardia.app") };

const args = process.argv.slice(2);
const sides = args.includes("--side") ? [args[args.indexOf("--side") + 1]] : ["before", "after"];
const names = args.filter((a, i) => !a.startsWith("--") && args[i - 1] !== "--side");
const USAGE = `usage: node apps/videos/scripts/fixes/gpui-run.mjs <scene>... [--side before|after]

Films scenes/<scene>.mjs on two GPUI builds (BEFORE_APP, AFTER_APP) in hidden instances: an ad hoc signed scratch copy
of each build, ARDIA_BACKGROUND=1, a scratch ARDIA_DATA_DIR, an empty home folder of its own, so nothing reads the real
browsers' data, ARDIA_TEST_INPUT=1 for control-socket input, and ARDIA_FRAME_TAP, which films each window from inside
the app. Writes footage/<side>/<scene>.mov and .json under FIXES_SCRATCH for gen.py.`;
if (!names.length || args.includes("--help")) {
  console.error(USAGE);
  process.exit(names.length ? 0 : 2);
}

function call(sock, method, params = {}, timeout = 20000) {
  return new Promise((resolve, reject) => {
    const client = connect(sock);
    let text = "";
    const timer = setTimeout(() => (client.destroy(), reject(new Error(`${method} timed out`))), timeout);
    client.on("connect", () => client.write(`${JSON.stringify({ id: 1, method, params })}\n`));
    client.on("data", (chunk) => {
      text += chunk;
      const end = text.indexOf("\n");
      if (end < 0) return;
      clearTimeout(timer);
      client.end();
      const reply = JSON.parse(text.slice(0, end));
      if (reply.error) reject(new Error(`${method}: ${reply.error.code} ${reply.error.message}`));
      else resolve(reply.result);
    });
    client.on("error", (error) => (clearTimeout(timer), reject(error)));
  });
}

function filmOf(tap, frame) {
  const films = existsSync(tap) ? readdirSync(tap).filter((f) => f.endsWith(".mp4")) : [];
  const probe = (f) => execFileSync("ffprobe", ["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height", "-of", "csv=p=0", join(tap, f)], { encoding: "utf8" }).trim().split(",").map(Number);
  const sized = films.map((f) => ({ f, size: probe(f), bytes: statSync(join(tap, f)).size }));
  const main = sized.filter((s) => s.size[0] >= frame[2] - 2 && s.size[1] >= frame[3] - 2).sort((a, b) => b.bytes - a.bytes)[0] ?? sized.sort((a, b) => b.bytes - a.bytes)[0];
  if (!main) throw new Error(`no film in ${tap}`);
  const log = join(tap, main.f.replace(/\.mp4$/, ".frames.txt"));
  const scale = Math.max(1, Math.round(main.size[0] / frame[2]));
  return { file: join(tap, main.f), size: main.size, scale, t0: statSync(log).birthtimeMs };
}

function context(sock, side, window) {
  const events = [];
  const callouts = [];
  let pointer = null;
  const now = () => Date.now();
  const input = (actions) => call(sock, "input", { window, actions });
  const ctx = {
    side,
    window,
    events,
    callouts,
    call: (method, params, timeout) => call(sock, method, params, timeout),
    input,
    sleep,
    mark: (mark) => events.push({ at: now(), mark }),
    callout: (text, extra = {}) => callouts.push({ at: now(), text, ...extra }),
    endCallout: () => {
      const open = callouts.findLast((c) => c.untilAt === undefined);
      if (open) open.untilAt = now();
    },
    async move(x, y) {
      await input([{ type: "move", x, y, native: true }]);
      pointer = { x, y };
      events.push({ at: now(), x, y });
    },
    async glide(x, y, ms = 450) {
      const from = pointer ?? { x, y };
      const steps = Math.max(1, Math.round(ms / 16));
      for (let i = 1; i <= steps; i++) {
        const k = i / steps;
        const e = k < 0.5 ? 4 * k * k * k : 1 - (-2 * k + 2) ** 3 / 2;
        await ctx.move(Math.round(from.x + (x - from.x) * e), Math.round(from.y + (y - from.y) * e));
        await sleep(16);
      }
    },
    async click(x, y) {
      if (!pointer || pointer.x !== x || pointer.y !== y) await ctx.glide(x, y);
      events.push({ at: now(), down: 1 });
      await input([{ type: "down", x, y, native: true }]);
      await sleep(90);
      await input([{ type: "up", x, y, native: true }]);
      events.push({ at: now(), up: 1 });
    },
    async drag(points, ms = 600) {
      const [first, ...rest] = points;
      if (!pointer || pointer.x !== first[0] || pointer.y !== first[1]) await ctx.glide(first[0], first[1]);
      events.push({ at: now(), down: 1 });
      await input([{ type: "down", x: first[0], y: first[1], native: true }]);
      let at = first;
      for (const next of rest) {
        const steps = Math.max(1, Math.round(ms / rest.length / 16));
        for (let i = 1; i <= steps; i++) {
          const x = Math.round(at[0] + ((next[0] - at[0]) * i) / steps);
          const y = Math.round(at[1] + ((next[1] - at[1]) * i) / steps);
          await input([{ type: "drag", x, y, native: true }]);
          pointer = { x, y };
          events.push({ at: now(), x, y });
          await sleep(16);
        }
        at = next;
      }
      await input([{ type: "up", x: at[0], y: at[1], native: true }]);
      events.push({ at: now(), up: 1 });
    },
    async key(keystroke, label) {
      if (label) ctx.mark(label);
      await input([{ type: "key", key: keystroke, native: true }]);
    },
    hide: () => events.push({ at: now(), hide: 1 }),
  };
  return ctx;
}

async function launched(app, data, env, switches) {
  const binary = binaryOf(app);
  const before = binaryPids(binary);
  execFileSync("open", ["-g", "-n", ...Object.entries(env).flatMap(([k, v]) => ["--env", `${k}=${v}`]), "--stdout", join(data, "app.log"), "--stderr", join(data, "app.log"), app, "--args", ...switches]);
  for (const end = Date.now() + 60000; Date.now() < end; await sleep(200)) {
    const pid = [...binaryPids(binary)].find((p) => !before.has(p));
    if (pid) return pid;
  }
  throw new Error(`${app} didn't start`);
}

async function shoot(scene, name, side) {
  const app = prepareApp(builds[side], join(scratch, "apps", side), { adhoc: true, entitlements: INJECTION_ENTITLEMENTS });
  const data = join(dataRoot, `${name}-${side}`);
  rmSync(data, { recursive: true, force: true });
  mkdirSync(data, { recursive: true });
  writeFileSync(join(data, "session.json"), readFileSync(join(scratch, scene.session)));
  writeFileSync(join(data, "telemetry.json"), JSON.stringify({ sharing: false, decidedAt: 1, askDoneAt: 1 }));
  const switches = [`--host-resolver-rules=MAP *.example 127.0.0.1:${sitesPort}`, ...(scene.switches ?? [])];
  const pid = await launched(app, data, filmEnv(data, scene), switches);
  let ctx = null;
  const sock = join(data, "ArdiaControl.sock");
  try {
    for (const end = Date.now() + 60000; ; await sleep(300)) {
      const status = await call(sock, "status").catch(() => null);
      if (status?.started) {
        if (status.engine === "mock") throw new Error(`${name} ${side}: Chromium didn't load (see ${join(data, "app.log")})`);
        break;
      }
      if (Date.now() > end) throw new Error(`${name} ${side}: the control socket never answered`);
    }
    ctx = context(sock, side, (await call(sock, "status")).focusedWindow);
    await sleep(scene.boot ?? 5000);
    if (scene.setup) await scene.setup(ctx);
    await sleep(scene.settle ?? 2000);
    await scene.act(ctx);
    await sleep(scene.tail ?? 1500);
  } finally {
    await call(sock, "quit").catch(() => null);
    for (const end = Date.now() + 20000; Date.now() < end && binaryPids(binaryOf(app)).has(pid); ) await sleep(250);
    if (binaryPids(binaryOf(app)).has(pid)) process.kill(pid, "SIGTERM");
    await sleep(1000);
  }
  return { data, ctx };
}

async function film(scene, name, side) {
  const frame = JSON.parse(readFileSync(join(scratch, scene.session), "utf8")).windows[0].frame;
  const { data, ctx } = await shoot(scene, name, side);
  const { file, size, scale, t0 } = filmOf(join(data, "tap"), frame);
  const dest = join(scratch, "footage", side);
  mkdirSync(dest, { recursive: true });
  copyFileSync(file, join(dest, `${name}.mov`));
  const seconds = (at) => Math.round(at - t0) / 1000;
  const events = ctx.events.map(({ at, ...e }) => ({ t: seconds(at), ...e }));
  const callouts = ctx.callouts.map(({ at, untilAt, ...c }) => ({ t: seconds(at), ...(untilAt ? { until: seconds(untilAt) } : {}), ...c }));
  writeFileSync(join(dest, `${name}.json`), JSON.stringify({ events, callouts, rect: [0, 0, Math.round(size[0] / scale), Math.round(size[1] / scale)], scale }, null, 1));
  const go = events.find((e) => e.mark === "go");
  console.log(`${name} ${side}: ${join(dest, `${name}.mov`)} ${size.join("x")} at ${scale}x, ${events.length} events, go at ${go?.t ?? "never"}`);
}

const server = await serveStandIns(sitesPort, join(scratch, "stand-ins"));
let failed = false;
for (const name of names) {
  const scene = (await import(join(here, "scenes", `${name}.mjs`))).default;
  for (const side of sides) {
    try {
      await film(scene, name, side);
    } catch (error) {
      failed = true;
      console.error(`${name} ${side}: ${error.stack ?? error}`);
    }
  }
}
server.close();
process.exit(failed ? 1 : 0);
