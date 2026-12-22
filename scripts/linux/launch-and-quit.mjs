#!/usr/bin/env node
// Opens an unpacked Linux package on a data folder, waits until its window is up, and quits it cleanly.
//
//   node scripts/linux/launch-and-quit.mjs --app DIR --data DIR [--wayland]
//
// Run it twice on one data folder to see a second launch. An empty folder gets the smoke test's one-window session.
import { spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { displayLaunch, quitOnceReady, resolveAppLayout, seedSession, startSway } from "./smoke-gpui.mjs";

const LIMIT_MS = 90_000;

function endGroup(proc) {
  if (!proc.pid) return;
  try {
    process.kill(-proc.pid, "SIGKILL");
  } catch {}
}

export async function launchAndQuit({ app, data, wayland, env = process.env, limit = LIMIT_MS, launch = displayLaunch }) {
  const layout = resolveAppLayout(resolve(app));
  if (!existsSync(join(layout.runtime, "libardia_app.so"))) throw new Error(`${layout.runtime} has no libardia_app.so: such an old package ignores the data folder and would open your own profile`);
  mkdirSync(data, { recursive: true, mode: 0o700 });
  const home = join(resolve(data), "home");
  const homes = { HOME: home, XDG_CONFIG_HOME: join(home, ".config"), XDG_CACHE_HOME: join(home, ".cache"), XDG_DATA_HOME: join(home, ".local/share"), XDG_STATE_HOME: join(home, ".local/state") };
  for (const folder of Object.values(homes)) mkdirSync(folder, { recursive: true, mode: 0o700 });
  if (!existsSync(join(data, "session.json"))) seedSession(data);
  const runtime = wayland ? mkdtempSync(join(tmpdir(), "ardia-sway-")) : null;
  const sway = wayland ? await startSway(runtime) : null;
  const { command, args, env: appEnv } = launch({ wayland: sway, noSandbox: true }, layout.launcher, { ...env, ...homes, ARDIA_BACKGROUND: "1", ARDIA_DATA_DIR: resolve(data) });
  const proc = spawn(command, args, { cwd: layout.runtime, env: appEnv, detached: true, stdio: ["ignore", "ignore", "inherit"] });
  const stopped = new AbortController();
  const exited = once(proc, "exit").then(([code, signal]) => ({ code, signal }), (error) => ({ error })).finally(() => stopped.abort());
  const timer = setTimeout(() => endGroup(proc), limit);
  try {
    const asked = await quitOnceReady(resolve(data), { signal: stopped.signal, until: Date.now() + limit });
    const { code, signal, error } = await exited;
    if (error) throw new Error(`Ardia couldn't be started: ${error.message}`);
    if (!asked) throw new Error(`Ardia ended before its window was ready (code=${code}, signal=${signal})`);
    if (code !== 0) throw new Error(`Ardia didn't quit cleanly (code=${code}, signal=${signal})`);
  } finally {
    clearTimeout(timer);
    endGroup(proc);
    await sway?.stop();
    if (runtime) rmSync(runtime, { recursive: true, force: true });
  }
}

if (process.argv[1] && existsSync(process.argv[1]) && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))) {
  try {
    const { values } = parseArgs({ options: { app: { type: "string" }, data: { type: "string" }, wayland: { type: "boolean", default: false }, help: { type: "boolean", short: "h" } } });
    if (values.help) {
      const lines = readFileSync(fileURLToPath(import.meta.url), "utf8").split("\n").slice(1);
      console.log(lines.slice(0, lines.findIndex((line) => !line.startsWith("//"))).map((line) => line.replace(/^\/\/ ?/, "")).join("\n"));
    } else {
      if (!values.app || !values.data) throw new Error("--app and --data are needed");
      await launchAndQuit(values);
      console.log("Ardia opened its window and quit cleanly");
    }
  } catch (error) {
    console.error(`launch-and-quit: ${error.message}`);
    process.exitCode = 1;
  }
}
