import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { cacheOf, ciStatus, writeJson, fixture, until } from "./ci-status-fixtures.mjs";

test("readers queued behind other watched runs wait for their turn instead of giving up", async (t) => {
  const { env, dir } = fixture(t);
  const ids = Array.from({ length: 12 }, (_, i) => 301 + i);
  for (const id of ids) {
    writeJson(join(dir, `run-${id}.json`), { id, path: ".github/workflows/agent-check.yml", status: "completed", conclusion: "success", display_title: `old ${id}` });
  }
  const waits = ids.map(
    (id) =>
      new Promise((resolve) => {
        const child = spawn(ciStatus, ["--run", String(id), "--wait", "--deadline", "60"], { env: { ...env, AC_CI_POLL: "0.05", AC_CI_OLD_RUNS_PER_POLL: "1" }, stdio: "ignore" });
        child.on("exit", resolve);
      }),
  );
  assert.deepEqual(await Promise.all(waits), ids.map(() => 0), "every queued reader got its answer, none gave up with 2");
});

test("one --deadline covers the first read too", (t) => {
  const { run } = fixture(t);
  const started = Date.now();
  const late = run(["--wait", "7", "--until", "green", "--deadline", "0.5"], { FAKE_GH_SLOW: "3" });
  assert.equal(late.status, 124, late.stderr);
  assert.ok(Date.now() - started < 5000, `returned after ${Date.now() - started} ms`);
});

test("a run is read from the cache, and an older one is fetched once it's watched", (t) => {
  const { dir, run, calls } = fixture(t);
  const recent = run(["--run", "900"]);
  assert.equal(recent.status, 0, recent.stderr);
  assert.match(recent.stdout, /run 900 success \.github\/workflows\/agent-check\.yml/);
  writeJson(join(dir, "run-123.json"), { id: 123, name: "Agent check", path: ".github/workflows/agent-check.yml", status: "in_progress", conclusion: null, display_title: "old" });
  const older = run(["--run", "123"]);
  assert.equal(older.status, 0, older.stderr);
  assert.match(older.stdout, /run 123 in_progress/);
  writeJson(join(dir, "run-123.json"), { id: 123, path: ".github/workflows/agent-check.yml", status: "completed", conclusion: "failure", display_title: "old" });
  const done = run(["--run", "123", "--wait", "--deadline", "30"]);
  assert.equal(done.status, 1, "a run that didn't succeed ends the wait with 1");
  assert.match(done.stdout, /run 123 failure/);
  assert.ok(calls().some((line) => line.endsWith("actions/runs/123 -i")));
});

test("a wait gives up with 124 at its deadline, and an unreachable GitHub answers 2", (t) => {
  const { run } = fixture(t);
  const late = run(["--wait", "7", "--until", "green", "--deadline", "0.5"]);
  assert.equal(late.status, 124, late.stderr);
  const down = fixture(t);
  const failed = down.run(["7"], { FAKE_GH_DOWN: "1", FAKE_GH_DOWN_MESSAGE: "dial tcp: connection refused" });
  assert.equal(failed.status, 2);
  assert.match(failed.stderr, /no fresh answer for #7 \(graphql: dial tcp: connection refused; runs: dial tcp: connection refused/);
});

test("a finished run is forgotten once it was read, so the poller stops asking for it", async (t) => {
  const { env, dir, run, calls } = fixture(t);
  const old = (id, status, conclusion) => writeJson(join(dir, `run-${id}.json`), { id, path: ".github/workflows/agent-check.yml", status, conclusion, display_title: "old" });
  old(123, "completed", "success");
  old(456, "in_progress", null);
  assert.equal(run(["--run", "123", "--wait", "--deadline", "30"]).status, 0);
  const asked = (id) => calls().filter((line) => line.endsWith(`actions/runs/${id} -i`)).length;
  const before = asked(123);
  const reader = spawn(ciStatus, ["--run", "456", "--wait", "--deadline", "60"], { env, stdio: "ignore" });
  t.after(() => reader.kill("SIGKILL"));
  await until(() => asked(456) >= 8, 50_000, "the poller to ask eight more times");
  assert.ok(asked(123) - before <= 1, `the finished run was asked for ${asked(123) - before} more times`);
});

test("a reader at the end of the queue keeps its turn when the finished runs before it are dropped", async (t) => {
  const { env, run } = fixture(t);
  const drainingPoller = `import fcntl, json, os, sys, time
cache = sys.argv[1]
watch = os.path.join(cache, "watch")
os.makedirs(watch)
lock = open(os.path.join(cache, "poller.lock"), "a")
fcntl.flock(lock, fcntl.LOCK_EX)
ahead = [os.path.join(watch, f"run-{number}") for number in range(301, 312)]
for path in ahead:
    open(path, "w").close()
print("ready", flush=True)
while not os.path.exists(os.path.join(watch, "run-777")):
    time.sleep(0.01)
for poll in range(1, 100):
    if ahead and poll > 1:
        os.unlink(ahead.pop())
    now = time.time()
    done = {} if ahead else {"777": {"id": 777, "status": "completed", "conclusion": "success", "fetched_at": now}}
    status = {"repo": "example/repo", "fetched_at": now, "errors": [], "failed": [], "prs": {}, "runs": done, "poll": poll}
    with open(os.path.join(cache, "next"), "w") as out:
        json.dump(status, out)
    os.replace(os.path.join(cache, "next"), os.path.join(cache, "status.json"))
    time.sleep(0.15)`;
  const poller = spawn("python3", ["-c", drainingPoller, cacheOf(env)], { stdio: ["ignore", "pipe", "inherit"] });
  t.after(() => poller.kill("SIGKILL"));
  await new Promise((resolve) => poller.stdout.once("data", resolve));
  const last = run(["--run", "777", "--wait", "--deadline", "50"], { AC_CI_OLD_RUNS_PER_POLL: "1" });
  assert.equal(last.status, 0, last.stderr);
});

test("runs still going are read from two lists, and each is asked for by itself only once it has finished", async (t) => {
  const { env, setRuns, calls } = fixture(t);
  const ids = Array.from({ length: 12 }, (_, i) => 601 + i);
  const runs = (status, conclusion) => ids.map((id, i) => ({ id, path: ".github/workflows/agent-check.yml", status: status ?? (i % 2 ? "queued" : "in_progress"), conclusion, display_title: `run ${id}` }));
  const asked = (id) => calls().filter((line) => line.endsWith(`actions/runs/${id} -i`)).length;
  const polls = () => calls().filter((line) => line.includes("status=in_progress")).length;
  setRuns(...runs(null, null));
  const waits = ids.map(
    (id) =>
      new Promise((resolve) => {
        const child = spawn(ciStatus, ["--run", String(id), "--wait", "--deadline", "60"], { env, stdio: "ignore" });
        child.on("exit", resolve);
      }),
  );
  const watching = () => ids.every((id) => existsSync(join(cacheOf(env), "watch", `run-${id}`)));
  await until(watching, 40_000, "every reader to be waiting");
  const seen = polls();
  await until(() => polls() >= seen + 5, 40_000, "five more polls");
  assert.deepEqual(ids.map(asked), ids.map(() => 0), "no run was asked for while it was in a list");
  setRuns(...runs("completed", "success"));
  assert.deepEqual(await Promise.all(waits), ids.map(() => 0));
  for (const id of ids) assert.ok(asked(id) >= 1 && asked(id) <= 3, `run ${id} was asked for ${asked(id)} times`);
});

test("a run missing from both lists is finished only when its own answer says so", async (t) => {
  const { env, dir, setRuns, calls } = fixture(t);
  const answer = (status, conclusion) => writeJson(join(dir, "run-777.json"), { id: 777, path: ".github/workflows/agent-check.yml", status, conclusion, display_title: "beyond the first 100" });
  setRuns(...Array.from({ length: 100 }, (_, i) => ({ id: 9_000 + i, path: ".github/workflows/land.yml", status: "in_progress", conclusion: null })));
  answer("in_progress", null);
  let ended = null;
  const reader = spawn(ciStatus, ["--run", "777", "--wait", "--deadline", "60"], { env, stdio: "ignore" });
  const exited = new Promise((resolve) => reader.on("exit", resolve)).then((code) => (ended = code));
  t.after(() => reader.kill("SIGKILL"));
  await until(() => calls().filter((line) => line.endsWith("actions/runs/777 -i")).length >= 5, 50_000, "five answers of its own");
  assert.equal(ended, null, "the wait goes on while the run says it is in progress");
  answer("completed", "failure");
  assert.equal(await exited, 1);
});
