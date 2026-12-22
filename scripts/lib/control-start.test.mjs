import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join, relative } from "node:path";
import { createInterface } from "node:readline";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { connectControlSocket } from "../agent/film-flow-lib.mjs";
import { waitStarted } from "../verify-packaged-features.mjs";
import { START_LIMIT_MS, waitForStart } from "./control-start.mjs";

const NOT_IN_TIME = Object.assign(new Error("control method hello failed: failed - Ardia didn't answer in time; the request may still run."), { code: "failed" });
const HELLO = { app: "Ardia", version: "0.2.53" };
const STARTED = { started: true, windows: 1 };

function slowApp({ socketAt = 0, answersAt = 0, windowAt = 0, answerLimit = 5_000 } = {}) {
  let time = 0;
  const asked = [];
  return {
    asked,
    now: () => time,
    wait: async (ms) => { time += ms; },
    connect: async () => (time >= socketAt ? {} : null),
    request: async (method) => {
      asked.push(method);
      if (time < answersAt) {
        const left = answersAt - time;
        time += Math.min(left, answerLimit);
        if (left > answerLimit) throw NOT_IN_TIME;
      }
      return method === "hello" ? HELLO : { started: time >= windowAt, windows: time >= windowAt ? 1 : 0 };
    },
  };
}

test("an app whose main thread is busy longer than its own answer limit still counts as starting", async () => {
  const app = slowApp({ socketAt: 3_000, answersAt: 24_000, windowAt: 30_000 });
  assert.deepEqual(await waitForStart({ ...app, protocol: 4 }), { hello: HELLO, status: STARTED });
  assert.ok(app.now() >= 30_000 && app.now() < START_LIMIT_MS);
});

test("socket, hello and first window share one limit", async () => {
  for (const slow of [{ socketAt: Infinity }, { answersAt: Infinity }, { windowAt: Infinity }, { socketAt: 60_000, answersAt: 200_000 }]) {
    const app = slowApp(slow);
    await assert.rejects(waitForStart({ ...app, protocol: 4 }), /didn't finish starting in time/);
    assert.ok(app.now() >= START_LIMIT_MS && app.now() <= START_LIMIT_MS + 5_200, `${JSON.stringify(slow)} gave up at ${app.now()}`);
  }
});

test("any other answer fails at once", async () => {
  for (const [error, expected] of [
    [Object.assign(new Error("control method hello failed: failed - Control is off."), { code: "failed" }), /Control is off/],
    [Object.assign(new Error("control socket closed before replying"), { code: "closed" }), /closed before replying/],
  ]) {
    const app = slowApp();
    await assert.rejects(waitForStart({ ...app, protocol: 4, request: async () => { throw error; } }), expected);
    assert.equal(app.now(), 0);
  }
  await assert.rejects(waitForStart({ ...slowApp(), protocol: 4, request: async () => ({ app: "Other" }) }), /hello returned/);
  await assert.rejects(waitForStart({ ...slowApp({ socketAt: Infinity }), protocol: 4, alive: () => { throw new Error("Ardia exited"); } }), /Ardia exited/);
});

test("the film tool's own socket client waits through a busy start, and stops at any other answer", async (t) => {
  const folder = mkdtempSync(join(tmpdir(), "ardia-start-"));
  const answers = [];
  const server = createServer((socket) => {
    createInterface({ input: socket }).on("line", (line) => {
      const { id, method } = JSON.parse(line);
      const error = answers.shift();
      socket.write(`${JSON.stringify(error ? { id, error } : { id, result: method === "hello" ? HELLO : STARTED })}\n`);
    });
  });
  const path = join(folder, "control.sock");
  await new Promise((ready) => server.listen(path, ready));
  const client = await connectControlSocket(path);
  t.after(() => {
    client.close();
    server.close();
    rmSync(folder, { recursive: true, force: true });
  });
  let id = 0;
  const start = () => waitForStart({ request: (method, params) => client.request(++id, method, params), protocol: 4, wait: async () => {} });
  const busy = { code: "failed", message: "Ardia didn't answer in time; the request may still run." };
  answers.push(busy, busy);
  assert.deepEqual(await start(), { hello: HELLO, status: STARTED });
  assert.equal(id, 4);
  answers.push({ code: "disabled", message: "Control is off." });
  await assert.rejects(start(), { code: "disabled", message: "disabled: Control is off." });
});

test("the packaged feature checks wait for a busy app within the same limit", async () => {
  const app = slowApp({ answersAt: 24_000, windowAt: 30_000 });
  await waitStarted({ call: app.request }, app);
  assert.ok(app.now() >= 30_000);
  const stuck = slowApp({ answersAt: Infinity });
  await assert.rejects(waitStarted({ call: stuck.request }, stuck), /never answered hello/);
});

test("no script asks a starting Ardia for hello only once", () => {
  const root = join(dirname(fileURLToPath(import.meta.url)), "..");
  const waits = new Set(["benchmarks/desktop/gpui-driver.mjs", "lib/control-start.mjs", "linux/reauth-check.mjs", "linux/smoke-gpui.mjs", "verify-packaged-features.mjs", "windows/film-gpui.ps1", "windows/peek-clicks-gpui.ps1", "windows/smoke-gpui.ps1"]);
  const asking = readdirSync(root, { recursive: true })
    .filter((path) => /\.(?:mjs|ps1)$/.test(path) && !/\.test\.mjs$|fixtures/.test(path))
    .filter((path) => /"hello",? *(?:@?\{)/.test(readFileSync(join(root, path), "utf8")))
    .map((path) => relative(root, join(root, path)).replaceAll("\\", "/"));
  assert.deepEqual(asking.sort(), [...waits].sort());
});
