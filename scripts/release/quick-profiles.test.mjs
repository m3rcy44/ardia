import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { commandEnv, ownFolders, parseArgs, seed, SLOW_MS, verdict } from "./quick-profiles.mjs";

const SCRIPT = fileURLToPath(new URL("./quick-profiles.mjs", import.meta.url));
const row = (app, round, ms = 150, more = {}) => ({
  app,
  round,
  pages: Array.from({ length: 6 }, (_, i) => ({ name: `page ${i + 1}`, ms })),
  limitLetGo: false,
  letGoEarly: true,
  ...more,
});
const rows = (ms, more) => Array.from({ length: 10 }, (_, i) => row("candidate", i + 1, ms, more));
const hung = [row("control", 1, null), row("control", 2, null)];
const judge = (candidate, control = hung) => verdict({ candidate, control, rounds: 10 }).result;

test("a clean candidate passes only beside a control that hung", () => {
  assert.equal(judge(rows()), "PASSED");
  assert.equal(judge(rows(), [row("control", 1), row("control", 2)]), "PROVES NOTHING");
  assert.equal(judge(rows(), []), "PROVES NOTHING");
});

test("a stuck page, a slow page or the time limit fails the candidate, whatever the control did", () => {
  for (const control of [hung, []]) {
    assert.equal(judge([...rows().slice(1), row("candidate", 1, null)], control), "FAILED");
    assert.equal(judge([...rows().slice(1), row("candidate", 1, SLOW_MS)], control), "FAILED");
    assert.equal(judge([...rows().slice(1), row("candidate", 1, 150, { limitLetGo: true })], control), "FAILED");
  }
  assert.equal(judge(rows(SLOW_MS - 1)), "PASSED");
});

test("missing rounds, broken rounds and a trigger that never came prove nothing", () => {
  assert.equal(judge(rows().slice(1)), "PROVES NOTHING");
  assert.equal(judge([...rows().slice(1), row("candidate", 1, 150, { pages: [], error: "it didn't start" })]), "PROVES NOTHING");
  assert.equal(judge(rows(150, { letGoEarly: false })), "PROVES NOTHING");
  assert.equal(judge(rows(), [hung[0], row("control", 2, 150, { error: "it didn't start" })]), "PROVES NOTHING");
});

test("only folders the check made are deleted", () => {
  const outside = mkdtempSync(join(tmpdir(), "quick-profiles-test-"));
  try {
    writeFileSync(join(outside, "kept"), "");
    const folders = ownFolders();
    const made = folders.make(join(outside, "made-"));
    mkdirSync(join(made, "inside"));
    for (const other of [outside, join(made, "inside"), "", "/"]) assert.throws(() => folders.remove(other), /isn't a folder this check made/);
    folders.removeAll();
    assert.equal(existsSync(made), false);
    assert.throws(() => folders.remove(made), /isn't a folder this check made/);
    assert.equal(existsSync(join(outside, "kept")), true);
  } finally {
    rmSync(outside, { recursive: true, force: true });
  }
});

test("the copy and the ardia command both keep usage data off", () => {
  const data = mkdtempSync(join(tmpdir(), "quick-profiles-test-"));
  try {
    seed(data);
    const choice = JSON.parse(readFileSync(join(data, "telemetry.json"), "utf8"));
    assert.equal(choice.sharing, false);
    assert.ok(choice.decidedAt && choice.askDoneAt);
  } finally {
    rmSync(data, { recursive: true, force: true });
  }
  const env = commandEnv("/scratch");
  assert.equal(env.DO_NOT_TRACK, "1");
  assert.equal(env.ARDIA_TELEMETRY, "0");
  assert.equal(env.HOME, "/scratch");
});

test("it needs the candidate and a different control", () => {
  assert.deepEqual(parseArgs(["/a.app", "/b.app", "--rounds", "3"]), { candidate: "/a.app", control: "/b.app", rounds: 3 });
  for (const argv of [[], ["/a.app"], ["/a.app", "/a.app"], ["/a.app", "/b.app", "--rounds", "0"], ["/a.app", "/b.app", "--fast"]]) assert.throws(() => parseArgs(argv));
});

test("the help and a wrong call end as the guide says", () => {
  const help = spawnSync(process.execPath, [SCRIPT, "--help"], { encoding: "utf8" });
  assert.equal(help.status, 0);
  for (const result of ["PASSED", "FAILED", "PROVES NOTHING"]) assert.match(help.stdout, new RegExp(result));
  const wrong = spawnSync(process.execPath, [SCRIPT], { encoding: "utf8" });
  assert.equal(wrong.status, 2);
  assert.match(wrong.stderr, /PROVES NOTHING\n$/);
});

test("the release guide names the check, and no workflow runs it", () => {
  const guide = readFileSync(new URL("../../.agents/guides/releasing.md", import.meta.url), "utf8");
  assert.match(guide, /scripts\/release\/quick-profiles\.mjs/);
  const release = readFileSync(new URL("../../.github/workflows/release.yml", import.meta.url), "utf8");
  assert.doesNotMatch(release, /quick-profiles\.mjs/);
});
