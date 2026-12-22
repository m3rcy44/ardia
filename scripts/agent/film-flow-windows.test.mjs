import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { SCENARIOS, UsageError, buildSessionSeed, checkAppPath } from "./film-flow-lib.mjs";
import { FILMING, checkPublishedSum, filmsMainWindow, onHostedRunner, prepareData, realSteps, windowOnDesktop, windowsDeps } from "./film-flow-windows.mjs";

const recorder = readFileSync(new URL("../windows/film-gpui.ps1", import.meta.url), "utf8");
const adapter = readFileSync(new URL("./film-flow-windows.mjs", import.meta.url), "utf8");
const realStepsOf = (name) => SCENARIOS[name].actions.filter(({ type }) => type === "rpc").flatMap((action) => realSteps(action) ?? []);

function scratch(t) {
  const dir = mkdtempSync(join(tmpdir(), "film-windows-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}

test("the recorder starts from the scenario's own files, in a window the desktop can hold", (t) => {
  const [dataDir, data] = [scratch(t), scratch(t)];
  const session = buildSessionSeed({ scenario: SCENARIOS["sidebar-outer-edge"], mode: "light" });
  writeFileSync(join(dataDir, "session.json"), JSON.stringify(session));
  writeFileSync(join(dataDir, "telemetry.json"), '{"sharing":false}');
  writeFileSync(join(dataDir, "app.log"), "");
  prepareData({ dataDir }, data);
  const written = JSON.parse(readFileSync(join(data, "session.json"), "utf8"));
  assert.deepEqual(written.profiles.default.theme, SCENARIOS["sidebar-outer-edge"].seed.profileTheme);
  assert.deepEqual(written.windows[0].frame, [8, 8, 1296, 808]);
  assert.deepEqual({ ...written, windows: [] }, { ...session, windows: [] });
  assert.equal(readFileSync(join(data, "telemetry.json"), "utf8"), '{"sharing":false}');
  assert.ok(!existsSync(join(data, "app.log")) && !existsSync(join(data, "release-notes.json")));
});

test("a Peek is a real Shift-click on the page, and a list scroll is a real mouse wheel", () => {
  const peek = realStepsOf("peek");
  assert.deepEqual(peek.slice(0, 3), ["keydown shift", "click page:120,70 left", "keyup shift"]);
  assert.equal(peek.length, 6);
  const wheel = realStepsOf("media-marquee");
  assert.deepEqual([...new Set(wheel)], ["wheel window:130,360 down", "wheel window:130,360 up"]);
  for (const step of [...peek, ...wheel, `note ${FILMING}`, "wait 2"]) assert.match(recorder, new RegExp(`^ +"${step.split(" ")[0]}" \\{`, "m"));
  assert.match(recorder, /Write-Host "step done"/);
  assert.match(recorder, /Say "window \$\(\$rect\.Left\),\$\(\$rect\.Top\) to \$\(\$rect\.Right\),\$\(\$rect\.Bottom\) on a \$\(\$screen\.Width\)x\$\(\$screen\.Height\) desktop/);
});

test("a step the recorder could only half do is refused", () => {
  for (const modifiers of [4, 5]) assert.throws(() => realSteps({ method: "tabs.click", params: { x: 1, y: 2, modifiers } }), /can't hold every key/);
  assert.deepEqual(realSteps({ method: "tabs.click", params: { x: 1, y: 2, modifiers: 10 } }), ["keydown ctrl+shift", "click page:1,2 left", "keyup ctrl+shift"]);
  const scroll = { type: "scroll", native: true, x: 1, y: 2, dy: -3 };
  assert.throws(() => realSteps({ method: "input", params: { actions: [scroll, { type: "click", x: 1, y: 2 }] } }), /can't mix a real scroll/);
  assert.deepEqual(realSteps({ method: "input", params: { actions: [scroll] } }), ["wheel window:1,2 down"]);
});

test("cleaning up lets go of the keys first, and a recorder that already ended can't stop it", () => {
  const cleanup = recorder.slice(recorder.lastIndexOf("} finally {"));
  assert.match(cleanup, /^\} finally \{\n  try \{ \[FilmInput\]::LetGo\(\) \} catch/);
  assert.match(cleanup, /StandardInput\.Close\(\);[^\n]*\n  \} catch \{/);
  assert.match(cleanup, /Remove-Item -LiteralPath \$dataDir -Recurse/);
});

test("only a swipe is refused, because Windows has none to film", () => {
  const refused = Object.keys(SCENARIOS).filter((name) => {
    try {
      realStepsOf(name);
      return false;
    } catch (error) {
      assert.match(error.message, /no swipe between pages on Windows yet \(#12394\)/, name);
      return true;
    }
  });
  assert.deepEqual(refused, ["swipe-history"]);
});

test("the recorder refuses a data folder that could be a real profile, and sharing that could leave the machine", { skip: spawnSync("pwsh", ["-v"]).error && "needs pwsh" }, (t) => {
  const [root, other] = [scratch(t), scratch(t)];
  const [temp, app] = [join(root, "temp"), join(root, "app")];
  const made = (path) => (mkdirSync(path, { recursive: true }), path);
  made(app);
  const own = made(join(root, "own"));
  writeFileSync(join(root, "plan.json"), "{}");
  writeFileSync(join(root, "steps.txt"), 'setting appearance "light"\n');
  const refusal = (data, endpoint = "", runnerTemp = temp) => {
    const args = ["-NoProfile", "-File", fileURLToPath(new URL("../windows/film-gpui.ps1", import.meta.url)), "-App", app, "-Plan", join(root, "plan.json"), "-Scenario", join(root, "steps.txt"), "-Side", "before", "-Out", join(root, "out"), "-Data", data];
    const done = spawnSync("pwsh", args, { encoding: "utf8", env: { ...process.env, TMPDIR: own, TMP: own, TEMP: own, RUNNER_TEMP: runnerTemp, ARDIA_TEST_TELEMETRY_ENDPOINT: endpoint } });
    assert.notEqual(done.status, 0);
    return done.stderr.replace(/\x1b\[[\d;]*m/g, "").replace(/\s*\n[\s|]*/g, " ");
  };
  const good = made(join(temp, "good"));
  writeFileSync(join(good, "session.json"), "{}");
  const linked = made(join(temp, "linked"));
  symlinkSync(other, join(linked, "Chromium"), "junction");
  symlinkSync(other, join(temp, "link"), "junction");
  for (const data of [other, temp, join(temp, "..", "app"), made(join(temp, "a", "b")), linked, join(temp, "link")]) assert.match(refusal(data), /directly in RUNNER_TEMP/, data);
  assert.match(refusal(good, "", ""), /directly in RUNNER_TEMP/);
  assert.match(refusal(good), /put the settings in there/);
  const sharing = made(join(temp, "sharing"));
  writeFileSync(join(sharing, "telemetry.json"), '{"sharing":true}');
  for (const endpoint of ["", "https://ardia.dev/t", "http://127.0.0.1.example.com/", "http://localhost:1@example.com/", "http://LOCALHOST:9000/otel"]) assert.match(refusal(sharing, endpoint), /must be a local http address/, endpoint);
  assert.deepEqual(readdirSync(own).filter((name) => name.startsWith("ardia-film-")), [], "a refused folder leaves no copy");
});

test("the recording is cropped to the part of Ardia's window that is on the desktop", () => {
  assert.deepEqual(windowOnDesktop("[before] window 8,8 to 1433,829 on a 1440x900 desktop, in front: True"), { x: 16, y: 10, width: 1408, height: 810 });
  assert.deepEqual(windowOnDesktop("window -7,0 to 1447,907 on a 1440x900 desktop"), { x: 1, y: 2, width: 1438, height: 896 });
  assert.throws(() => windowOnDesktop("starting"), /never said where/);
});

test("the recorder films until it is told to stop, however slow a step is", () => {
  assert.match(recorder, /\[switch\]\$Live/);
  assert.match(recorder, /if \(\$null -eq \$line\.Result -or \$line\.Result\.Trim\(\) -eq "stop"\) \{ return \}/);
  assert.match(adapter, /"-Live"\]/);
  assert.equal(adapter.match(/stdin\.end\("stop\\n"\)/g).length, 1);
});

test("a scenario that films the Settings window is refused, since the recorder crops to the main one", () => {
  const settings = Object.values(SCENARIOS).filter(({ window }) => window !== "main");
  assert.ok(settings.some(({ name }) => name === "settings-general"));
  for (const { window } of settings) assert.throws(() => filmsMainWindow(window), /films the settings window/);
  assert.match(adapter, /filmsMainWindow\(windowKind\);/);
});

test("the film's start is the time ffmpeg wrote down, not the time its file was finished", () => {
  assert.match(recorder, /"FFREPORT"\] = "file=\$Side-ffmpeg\.log:level=32"/);
  assert.match(adapter, /recordingStartMs\(readFileSync\(report, "utf8"\)\)/);
  assert.doesNotMatch(adapter, /mtimeMs/);
});

test("an installer runs only when it matches its published checksum", (t) => {
  const setup = join(scratch(t), "Ardia-1.2.3-windows-x64-setup.exe");
  writeFileSync(setup, "installer");
  assert.throws(() => checkPublishedSum(setup), /needs its published/);
  writeFileSync(`${setup}.sha256`, `${"0".repeat(64)}  Ardia.exe\n`);
  assert.throws(() => checkPublishedSum(setup), /doesn't match/);
  writeFileSync(`${setup}.sha256`, `${createHash("sha256").update("installer").digest("hex")}  Ardia.exe\n`);
  checkPublishedSum(setup);
});

test("Windows takes an installer or a copied folder, never an installed Ardia", (t) => {
  const app = join(scratch(t), "Ardia");
  mkdirSync(app);
  assert.throws(() => checkAppPath(app, { platform: "win32" }), UsageError);
  writeFileSync(join(app, "Ardia.exe"), "");
  assert.ok(checkAppPath(app, { platform: "win32" }));
  assert.ok(checkAppPath("/x/Ardia-1.2.3-windows-x64-setup.exe", { platform: "win32" }));
  const installed = "C:\\Users\\me\\AppData\\Local\\Programs\\Ardia";
  assert.throws(() => checkAppPath(installed, { platform: "win32", real: () => installed }), /installed/);
});

test("nobody's own Windows desktop is taken over", (t) => {
  assert.equal(onHostedRunner({ GITHUB_ACTIONS: "true", RUNNER_ENVIRONMENT: "self-hosted" }), false);
  assert.equal(onHostedRunner({}), false);
  if (!onHostedRunner()) assert.throws(() => windowsDeps().prepareAppCopy(scratch(t), scratch(t)), /only runs on a GitHub-hosted runner/);
});
