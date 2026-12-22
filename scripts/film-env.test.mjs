import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { filmEnv } from "../apps/videos/scripts/fixes/film-env.mjs";

const source = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");

test("a film run gets an empty home folder of its own, whatever the scene asks for", () => {
  const data = mkdtempSync(join(tmpdir(), "film-env-"));
  try {
    for (const scene of [{}, { env: { HOME: "/Users/someone", CFFIXED_USER_HOME: "/Users/someone", ARDIA_TEST: "controlHandoff=shown" } }]) {
      const env = filmEnv(data, scene);
      assert.equal(env.HOME, join(data, "home"));
      assert.equal(env.CFFIXED_USER_HOME, env.HOME);
      assert.deepEqual(readdirSync(env.HOME), []);
      assert.equal(env.ARDIA_TEST, scene.env?.ARDIA_TEST);
    }
  } finally {
    rmSync(data, { recursive: true, force: true });
  }
});

test("the film runner launches with that environment, and HOME is where the app looks for other browsers", () => {
  const runner = source("apps/videos/scripts/fixes/gpui-run.mjs");
  assert.match(runner, /launched\(app, data, filmEnv\(data, scene\), switches\)/);
  assert.match(runner, /function launched\(app, data, env, [^)]*\)[\s\S]{0,600}?Object\.entries\(env\)[^\n]*"--env"/);
  assert.match(source("crates/ardia-app/src/import/paths.rs"), /pub fn user_home\(\)[^}]*Platform::Mac \| Platform::Linux => "HOME"/);
});
