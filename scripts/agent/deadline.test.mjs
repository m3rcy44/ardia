import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const deadline = join(dirname(fileURLToPath(import.meta.url)), "deadline");
const scratch = mkdtempSync(join(tmpdir(), "deadline-test-"));
test.after(() => rmSync(scratch, { recursive: true, force: true }));

const exits = (pid) =>
  spawnSync("bash", ["-c", 'for _ in $(seq 400); do state="$(ps -o stat= -p "$1")"; [[ -z "$state" || "$state" == Z* ]] && exit 0; sleep 0.05; done; exit 1', "-", String(pid)]).status === 0;
const stopped = (pid) => exits(pid) || (process.kill(pid, "SIGKILL"), false);

const shellQuoted = (text) => `'${text.replaceAll("'", `'\\''`)}'`;
const helperScript = (pidFile) => `sleep 600 & echo $! > ${shellQuoted(pidFile)}; ${"$"}{EXIT_AFTER:-sleep 600}`;

const realSleep = spawnSync("bash", ["-c", "command -v sleep"], { encoding: "utf8" }).stdout.trim();
const recordedStopWaits = (name, wait = `exec ${shellQuoted(realSleep)} "$@"`) => {
  const bin = join(scratch, name);
  mkdirSync(bin);
  const log = join(bin, "waits");
  writeFileSync(join(bin, "sleep"), `#!/bin/bash\n[[ "$*" == 600 ]] && exec ${shellQuoted(realSleep)} 600\necho "$*" >> ${shellQuoted(log)}\n${wait}\n`, { mode: 0o755 });
  return {
    env: { ...process.env, PATH: `${bin}:${process.env.PATH}` },
    waits: () => (existsSync(log) ? readFileSync(log, "utf8").trim().split("\n").length : 0),
  };
};

test("at the deadline the command and the helpers it left behind are stopped, with exit 124", () => {
  const pidFile = join(scratch, "deadline.pid");
  const run = spawnSync(deadline, ["--timeout", "1", "--", "bash", "-c", helperScript(pidFile)], { encoding: "utf8", timeout: 25000 });
  assert.ifError(run.error);
  assert.equal(run.status, 124);
  assert.match(run.stderr, /stopped bash and everything it started at the 1 s deadline/);
  assert.ok(stopped(Number(readFileSync(pidFile, "utf8"))));
});

test("at the deadline a helper that moved to its own process group, as swiftpm-testing-helper does, is stopped too", () => {
  const pidFile = join(scratch, "own-group.pid");
  const run = spawnSync(deadline, ["--timeout", "1", "--", "bash", "-c", `perl -e 'setpgrp(0, 0); sleep 600' & echo $! > ${shellQuoted(pidFile)}; sleep 600`], { encoding: "utf8", timeout: 25000 });
  assert.ifError(run.error);
  assert.equal(run.status, 124);
  assert.ok(stopped(Number(readFileSync(pidFile, "utf8"))));
});

test("a helper in its own process group is stopped when its parent exits on its own", () => {
  const pidFile = join(scratch, "own-group-exit.pid");
  const run = spawnSync(deadline, ["--timeout", "60", "--", "bash", "-c", `perl -e 'setpgrp(0, 0); sleep 600' & echo $! > ${shellQuoted(pidFile)}; exit 5`], { encoding: "utf8", timeout: 25000 });
  assert.ifError(run.error);
  assert.equal(run.status, 5);
  assert.ok(stopped(Number(readFileSync(pidFile, "utf8"))));
});

test("a helper started in a new session that closed every inherited descriptor is stopped when its parent exits", () => {
  const pidFile = join(scratch, "new-session.pid");
  const tmp = join(scratch, "new-session-tmp");
  mkdirSync(tmp);
  const launcher = `import glob, os, subprocess, sys, time
helper = subprocess.Popen(["sleep", "30"], start_new_session=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
open(sys.argv[1], "w").write(str(helper.pid))
for _ in range(2000):
    if any(line.startswith(f"{helper.pid}\\t") for record in glob.glob(os.path.join(os.environ["TMPDIR"], "deadline-seen.*")) for line in open(record)):
        sys.exit(0)
    time.sleep(0.01)
sys.exit(3)
`;
  const run = spawnSync(deadline, ["--timeout", "60", "--", "python3", "-c", launcher, pidFile], { encoding: "utf8", env: { ...process.env, TMPDIR: tmp }, timeout: 60000 });
  assert.ifError(run.error);
  const helper = Number(readFileSync(pidFile, "utf8"));
  if (run.status !== 0) process.kill(helper, "SIGKILL");
  assert.equal(run.status, 0, "the watcher never recorded the helper while its parent was alive");
  assert.ok(stopped(helper));
});

for (const step of ["leader=$!", "watcher=$!"]) {
  test(`a TERM that reaches deadline at ${step}, right after it starts the command, stops the command and exits 130 (#8762)`, () => {
    const dir = mkdtempSync(join(scratch, "early-term-"));
    const ready = join(dir, "ready");
    const helperPid = join(dir, "helper.pid");
    const commandPid = join(dir, "command.pid");
    assert.equal(spawnSync("mkfifo", [ready]).status, 0);
    const line = readFileSync(deadline, "utf8").split("\n").indexOf(step) + 1;
    assert.ok(line > 0, `deadline has no line ${step}`);
    const fired = join(dir, "fired");
    const termAtStep = `+$((at = LINENO))$( [[ $at == ${line} && ! -e ${shellQuoted(fired)} ]] && { : > ${shellQuoted(fired)}; read -r _ < ${shellQuoted(ready)}; kill -TERM $$; } ) `;
    const command = `echo $$ > ${shellQuoted(commandPid)}; sleep 600 & echo $! > ${shellQuoted(helperPid)}; echo > ${shellQuoted(ready)}; wait`;
    const traced = 'PS4="$1"; shift; set -x; . "$0" "$@"';
    const run = spawnSync("bash", ["-c", traced, deadline, termAtStep, "--timeout", "60", "--", "bash", "-c", command], { stdio: "ignore", timeout: 60000 });
    assert.ifError(run.error);
    const helper = Number(readFileSync(helperPid, "utf8"));
    const leader = Number(readFileSync(commandPid, "utf8"));
    const stopped = exits(helper) && exits(leader);
    if (!stopped) for (const pid of [helper, leader]) spawnSync("kill", ["-KILL", String(pid)]);
    assert.equal(run.signal, null, "deadline died of the TERM before it could stop the command");
    assert.equal(run.status, 130);
    assert.ok(stopped, "the command or its helper outlived deadline");
  });
}

test("a command that exits on its own keeps its status and its helpers are stopped too", () => {
  const pidFile = join(scratch, "exit.pid");
  const run = spawnSync(deadline, ["--", "bash", "-c", helperScript(pidFile)], { stdio: "ignore", env: { ...process.env, EXIT_AFTER: "exit 3" }, timeout: 25000 });
  assert.ifError(run.error);
  assert.equal(run.status, 3);
  assert.ok(stopped(Number(readFileSync(pidFile, "utf8"))));
});

test("helpers left as zombies that nobody reaps don't hold the command's exit", { skip: process.platform !== "linux" && "subreapers are Linux-only" }, () => {
  const pidFile = join(scratch, "zombie-helper.pid");
  const subreaper = `import ctypes, os, subprocess, sys
assert ctypes.CDLL(None).prctl(36, 1) == 0, "prctl(PR_SET_CHILD_SUBREAPER) failed"
status = subprocess.run(sys.argv[2:]).returncode
helper = int(open(sys.argv[1]).read())
reaped, how = os.waitpid(helper, os.WNOHANG)
if reaped == 0:
    os.kill(helper, 9)
print(status, "stopped" if reaped and os.WIFSIGNALED(how) else "running")
while True:
    try:
        os.wait()
    except ChildProcessError:
        break
`;
  const helperExited = `helper="$(cat ${shellQuoted(pidFile)})"\nfor _ in $(seq 400); do state="$(ps -o stat= -p "$helper")"; [[ -z "$state" || "$state" == Z* ]] && exit 0; ${shellQuoted(realSleep)} 0.05; done`;
  const { env, waits } = recordedStopWaits("zombie-helper-bin", helperExited);
  const run = spawnSync("python3", ["-c", subreaper, pidFile, deadline, "--timeout", "60", "--", "bash", "-c", 'sleep 600 & echo $! > "$1"; exit 0', "-", pidFile], { encoding: "utf8", env, timeout: 40000 });
  assert.ifError(run.error);
  assert.equal(run.status, 0, run.stderr);
  const [status, helper] = run.stdout.trim().split(" ");
  assert.equal(status, "0");
  assert.equal(helper, "stopped");
  assert.equal(waits(), 1, "deadline kept waiting on a helper that was already a zombie");
});

test("a passing command exits 0 at once instead of waiting for its deadline", () => {
  const { env, waits } = recordedStopWaits("passing-bin");
  const run = spawnSync(deadline, ["--timeout", "60", "--", "true"], { env, timeout: 25000 });
  assert.ifError(run.error);
  assert.equal(run.status, 0);
  assert.equal(waits(), 0, "deadline waited to stop processes a command that had exited left none of");
});

test("a helper the command starts in a new session while it is being stopped is stopped too", () => {
  const pidFile = join(scratch, "replacement.pid");
  const script = join(scratch, "replacement.sh");
  const ready = join(scratch, "replacement-ready");
  assert.equal(spawnSync("mkfifo", [ready]).status, 0);
  writeFileSync(script, `pid_file=${shellQuoted(pidFile)}\ntrap 'perl -MPOSIX=setsid -e "setsid(); exec qw(sleep 600)" & echo $! > "$pid_file"; exit 0' TERM\nsleep 600 &\necho > ${shellQuoted(ready)}\nwait\n`);
  const run = spawnSync("bash", ["-c", 'deadline="$1"; script="$2"; "$deadline" --timeout 60 -- bash "$script" & d=$!; read -r _ < "$3"; kill -TERM $d; wait $d', "-", deadline, script, ready], { stdio: "ignore", timeout: 60000 });
  assert.ifError(run.error);
  assert.equal(run.status, 130);
  assert.ok(stopped(Number(readFileSync(pidFile, "utf8"))));
});

test("the command reads the wrapper's stdin", () => {
  const run = spawnSync(deadline, ["--timeout", "10", "--", "cat"], { input: "hello\n", encoding: "utf8" });
  assert.equal(run.status, 0);
  assert.equal(run.stdout, "hello\n");
});

test("bad arguments are refused with 64 and --help prints the header", () => {
  assert.equal(spawnSync(deadline, ["--timeout", "x", "--", "true"]).status, 64);
  assert.equal(spawnSync(deadline, ["--"]).status, 64);
  const help = spawnSync(deadline, ["--help"], { encoding: "utf8" });
  assert.equal(help.status, 0);
  assert.match(help.stdout, /swiftpm-testing-helper/);
});
