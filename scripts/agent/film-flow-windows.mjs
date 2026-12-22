import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { windowsPipes } from "../verify-packaged-features.mjs";
import { exited, linuxDeps, recordingStartMs, stop, whenPrinted } from "./film-flow-linux.mjs";

const RECORDER = fileURLToPath(new URL("../windows/film-gpui.ps1", import.meta.url));
const KEEP_IN_FRONT = fileURLToPath(new URL("../windows/keep-in-front.ps1", import.meta.url));
const DESKTOP = Object.freeze({ width: 1440, height: 900 });
const BORDER = Object.freeze({ side: 8, top: 2 });
export const FILMING = "film-flow is filming";

export const isWindowsPackage = (path) => /-setup\.exe$/i.test(path) || existsSync(join(path, "Ardia.exe"));
export const onHostedRunner = (env = process.env) => env.GITHUB_ACTIONS === "true" && env.RUNNER_ENVIRONMENT === "github-hosted";

const SEEDS = ["session.json", "telemetry.json", "onboarding.json", "release-notes.json"];
const FRAME = Object.freeze([8, 8, 1296, 808]);
const HELD = Object.freeze([[1, "alt"], [2, "ctrl"], [8, "shift"]]);

export function filmsMainWindow(windowKind = "main") {
  if (windowKind !== "main") throw new Error(`this scenario films the ${windowKind} window, and the Windows recorder can only crop to the main one yet`);
}

export function realSteps({ method, params }) {
  if (method === "tabs.click" && params.modifiers) {
    if (params.modifiers & ~HELD.reduce((known, [bit]) => known | bit, 0)) throw new Error(`the Windows recorder can't hold every key in tabs.click modifiers ${params.modifiers}`);
    const keys = HELD.filter(([bit]) => params.modifiers & bit).map(([, key]) => key).join("+");
    return [`keydown ${keys}`, `click page:${params.x},${params.y} left`, `keyup ${keys}`];
  }
  const native = method === "input" ? params.actions.filter((action) => action.native) : [];
  if (!native.length) return null;
  if (native.some(({ type, dx }) => type !== "scroll" || dx)) {
    throw new Error("Ardia has no swipe between pages on Windows yet (#12394), and a hosted runner has no touchpad to swipe on, so this would film something else");
  }
  if (native.length !== params.actions.length) throw new Error("the Windows recorder can't mix a real scroll with other input in one step; give each its own");
  return native.filter(({ dy }) => dy).map(({ x, y, dy }) => `wheel window:${x},${y} ${dy < 0 ? "down" : "up"}`);
}

export function prepareData(side, data) {
  for (const name of SEEDS.filter((seed) => existsSync(join(side.dataDir, seed)))) cpSync(join(side.dataDir, name), join(data, name));
  const session = JSON.parse(readFileSync(join(data, "session.json"), "utf8"));
  for (const window of session.windows) window.frame = [...FRAME];
  writeFileSync(join(data, "session.json"), JSON.stringify(session));
}

export function windowOnDesktop(printed) {
  const found = /window (-?\d+),(-?\d+) to (-?\d+),(-?\d+) on a (\d+)x(\d+) desktop/.exec(printed);
  if (!found) throw new Error(`the Windows recorder never said where Ardia's window is: ${printed.slice(-400)}`);
  const [left, top, right, bottom, width, height] = found.slice(1).map(Number);
  const x = Math.max(0, left + BORDER.side);
  const y = Math.max(0, top + BORDER.top);
  const even = (length) => length - (length % 2);
  return { x, y, width: even(Math.min(right - BORDER.side, width) - x), height: even(Math.min(bottom - BORDER.side, height) - y) };
}

export function checkPublishedSum(installer) {
  const published = `${installer}.sha256`;
  if (!existsSync(published)) throw new Error(`${basename(installer)} needs its published ${basename(published)} beside it`);
  const sum = createHash("sha256").update(readFileSync(installer)).digest("hex");
  if (readFileSync(published, "utf8").trim().split(/\s+/)[0].toLowerCase() !== sum) throw new Error(`${basename(installer)} doesn't match its published checksum`);
}

function run(command, args, what) {
  const done = spawnSync(command, args, { encoding: "utf8", timeout: 300_000 });
  if (done.status !== 0) throw new Error(`${what} failed: ${done.error?.message ?? (done.stderr || done.stdout || `exit ${done.status}`).trim().slice(-400)}`);
  return done.stdout.trim();
}

const powershell = (script, what) => run("powershell", ["-NoProfile", "-Command", script], what);

export function windowsDeps() {
  const recordings = new Map();
  const { asPressed, prefersReducedMotion, forgetLaunchServices, markAppCopyForgotten } = linuxDeps();
  return {
    asPressed,
    prefersReducedMotion,
    forgetLaunchServices,
    markAppCopyForgotten,
    prepareAppCopy(source, copyDir) {
      if (!onHostedRunner()) {
        throw new Error("filming takes over the Windows desktop and installs Ardia, so it only runs on a GitHub-hosted runner: scripts/agent/run --ci --runner windows");
      }
      const copy = join(copyDir, "Ardia");
      if (existsSync(join(source, "Ardia.exe"))) {
        cpSync(source, copy, { recursive: true });
      } else {
        checkPublishedSum(source);
        const installed = join(process.env.LOCALAPPDATA, "Programs", "Ardia");
        run(source, ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"], "the installer");
        cpSync(installed, copy, { recursive: true });
        rmSync(installed, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 });
      }
      if (!existsSync(join(copy, "ArdiaApp.dll"))) throw new Error(`${source} holds no ArdiaApp.dll`);
      return copy;
    },
    listPids(root) {
      const inside = `${root}\\`.replaceAll("'", "''");
      return powershell(`Get-Process | Where-Object { $_.Path -and $_.Path.StartsWith('${inside}', 'OrdinalIgnoreCase') } | ForEach-Object Id; exit 0`, "listing Ardia's processes")
        .split(/\s+/).filter(Boolean).map(Number);
    },
    async launchApp({ appCopy, env, side, actions, windowKind }) {
      filmsMainWindow(windowKind);
      const real = actions.filter(({ type }) => type === "rpc").flatMap((action) => realSteps(action) ?? []);
      const tapDir = env.ARDIA_FRAME_TAP;
      const temp = join(tapDir, "temp");
      const scenario = join(temp, "scenario.txt");
      const plan = join(temp, "plan.json");
      mkdirSync(temp, { recursive: true });
      writeFileSync(scenario, `wait 2\nnote ${FILMING}\n`);
      writeFileSync(plan, JSON.stringify({ [side.side]: { sha: basename(side.sourceApp).padEnd(10) } }));
      powershell(`Set-DisplayResolution -Width ${DESKTOP.width} -Height ${DESKTOP.height} -Force`, "resizing the desktop");
      const data = mkdtempSync(join(process.env.RUNNER_TEMP, "ardia-film-data-"));
      prepareData(side, data);
      const appEnv = { ...process.env, ...env, TEMP: temp, TMP: temp };
      delete appEnv.ARDIA_FRAME_TAP;
      const args = ["-NoProfile", "-File", RECORDER, "-App", appCopy, "-Plan", plan, "-Scenario", scenario, "-Side", side.side, "-Out", tapDir, "-Data", data, "-Live"];
      const recorder = spawn("pwsh", args, { env: appEnv, stdio: ["pipe", "pipe", "inherit"] });
      recorder.stdin.on("error", () => {});
      const recording = { recorder, temp, data, raw: join(tapDir, `${side.side}.mp4`), report: join(tapDir, `${side.side}-ffmpeg.log`) };
      recordings.set(tapDir, recording);
      spawn("pwsh", ["-NoProfile", "-File", KEEP_IN_FRONT, "-Recorder", String(recorder.pid), "-App", appCopy], { stdio: ["ignore", "ignore", "inherit"] });
      recorder.stdout.on("data", (text) => process.stderr.write(text));
      const printed = await whenPrinted(recorder, recorder.stdout, new RegExp(FILMING), "The Windows recorder", 150_000);
      if (real.length && !printed.includes("in front: True")) throw new Error("Windows kept another window in front of Ardia, so real keys and clicks would miss it");
      recording.window = windowOnDesktop(printed);
    },
    findSocket(socketPath) {
      const { temp } = recordings.get(join(dirname(socketPath), "tap"));
      const data = readdirSync(temp).find((name) => name.startsWith("ardia-film-"));
      const [recorders, free] = data ? windowsPipes(join(temp, data), readdirSync("\\\\.\\pipe\\")) : [];
      return free ?? recorders;
    },
    realInput(tapDir, method, params) {
      const steps = realSteps({ method, params });
      const { recorder } = recordings.get(tapDir);
      return steps && (async () => {
        for (const step of steps) {
          const done = whenPrinted(recorder, recorder.stdout, /step done/, `"${step}"`, 20_000);
          recorder.stdin.write(`${step}\n`);
          await done;
        }
      })();
    },
    appVersion: (appCopy) => JSON.parse(readFileSync(join(appCopy, "Ardia.build.json"), "utf8")).version,
    async stopFilming(tapDir) {
      const recording = recordings.get(tapDir);
      if (exited(recording.recorder)) throw new Error("the Windows recorder stopped before the scenario ended");
      recording.stoppedMs = Date.now();
    },
    async pickTapVideo(tapDir) {
      const { recorder, raw, report, window, stoppedMs } = recordings.get(tapDir);
      recorder.stdin.end("stop\n");
      if (!exited(recorder)) await new Promise((done) => recorder.once("exit", done));
      if (recorder.exitCode !== 0) throw new Error(`the Windows recorder exited ${recorder.exitCode}`);
      const startMs = recordingStartMs(readFileSync(report, "utf8"));
      if (!startMs) throw new Error("ffmpeg never said when the recording started");
      const video = join(tapDir, "window-0-0.mp4");
      run("ffmpeg", [
        "-v", "error", "-y", "-i", raw, "-t", String((stoppedMs - startMs) / 1000), "-vf", `crop=${window.width}:${window.height}:${window.x}:${window.y}`,
        "-c:v", "libx264", "-preset", "ultrafast", "-crf", "14", "-pix_fmt", "yuv420p", video,
      ], "cropping the recording to Ardia's window");
      writeFileSync(join(tapDir, "window-0-0.frames.txt"), `0.000 slot 0 dropped 0 capture_unix_ms ${startMs}\n`);
      return video;
    },
    async finishRecording(tapDir) {
      const { recorder, data } = recordings.get(tapDir) ?? {};
      recordings.delete(tapDir);
      if (recorder && !exited(recorder)) {
        spawnSync("taskkill", ["/T", "/F", "/PID", String(recorder.pid)]);
        await stop(recorder, "SIGKILL");
      }
      if (data) rmSync(data, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 });
    },
  };
}
