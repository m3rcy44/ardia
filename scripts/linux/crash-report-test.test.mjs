import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, test } from "node:test";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(new URL("./crash-report-test.sh", import.meta.url));
const linux = process.platform === "linux" && spawnSync("sudo", ["-n", "true"]).status === 0;

const FAKE = String.raw`#!/usr/bin/env python3
import glob, json, os, signal, socket, subprocess, sys, threading, time, urllib.request, uuid
bug = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "bug")).read()
data = os.environ["ARDIA_DATA_DIR"]
if bug.startswith("plants-a-link ") and not os.path.lexists(os.environ["HOME"] + "/b"):
    os.symlink(bug.split()[1], os.environ["HOME"] + "/b")
dumps = data + "/Chromium/Ardia Crash Reports"
os.makedirs(dumps, exist_ok=True)
page = "--type=renderer" in sys.argv
def crash(number, _):
    if bug == "reports-at-once":
        send("$exception", source="native_crash")
    if bug != "no-dump":
        open(f"{dumps}/{'renderer' if page else 'browser'}-{signal.Signals(number).name}-{uuid.uuid4()}.dmp", "w").close()
    signal.signal(number, signal.SIG_DFL)
    os.kill(os.getpid(), number)
for number in (signal.SIGSEGV, signal.SIGABRT, signal.SIGTRAP):
    signal.signal(number, crash)
signal.signal(signal.SIGTERM, lambda *_: (bug in ("dump-on-quit", "breaks-after-a-quit") and open(f"{dumps}/browser-SIGTERM-quit.dmp", "w").close(), os._exit(0)))
def pause():
    while True:
        time.sleep(0.2)
if page:
    urllib.request.urlopen(sys.argv[2] + "/shown").read()
    pause()
state = json.load(open(data + "/telemetry.json"))
broken = bug == "breaks-after-a-quit" and glob.glob(dumps + "/*-quit.dmp")
def send(event, **more):
    if state["sharing"] or bug == "sends-when-off" or event == "daily_active":
        attributes = [{"key": k, "value": {"stringValue": v}} for k, v in {"event": event, "uuid": str(uuid.uuid4()), **more}.items() if v]
        text = "SIGSEGV at 0x1234" if bug == "writes-beside-the-daily-count" and event == "daily_active" else event
        body = {"resourceLogs": [{"scopeLogs": [{"scope": {"name": "ardia.analytics"}, "logRecords": [{"body": {"stringValue": text}, "attributes": attributes}]}]}]}
        urllib.request.urlopen(urllib.request.Request(os.environ["ARDIA_TEST_TELEMETRY_ENDPOINT"], json.dumps(body).encode()))
os.makedirs(data + "/Telemetry/local", exist_ok=True)
with open(data + "/Telemetry/local/today.jsonl", "a") as log:
    log.write(json.dumps({"at": 1, "sent": state["sharing"], "event": "app_launched"}, separators=(",", ":")) + "\n")
pages = []
def devtools(server):
    while True:
        client = server.accept()[0]
        path = client.recv(4096).split()[1].decode()
        if path == "/json/list":
            body = json.dumps([{"type": "page", "url": url, "webSocketDebuggerUrl": f"ws://127.0.0.1/devtools/page/{number}"} for number, (url, _) in enumerate(pages)]).encode()
            client.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: %d\r\nConnection: close\r\n\r\n" % len(body) + body)
        else:
            client.sendall(b"HTTP/1.1 101 Switching Protocols\r\n\r\n")
            if b"Page.crash" in client.recv(4096):
                child = pages[int(path.split("/")[-1])][1]
                child.send_signal(signal.SIGTRAP)
                child.wait()
        client.close()
for argument in sys.argv:
    if argument.startswith("--remote-debugging-port="):
        threading.Thread(target=devtools, args=(socket.create_server(("127.0.0.1", int(argument.split("=")[1]))),), daemon=True).start()
def control(server):
    while True:
        client = server.accept()[0]
        for line in client.makefile():
            asked = json.loads(line)
            if asked["method"] == "new_tab":
                urllib.request.urlopen(asked["params"]["url"]).read()
                pages.append((asked["params"]["url"], subprocess.Popen([sys.executable, os.path.abspath(__file__), "--type=renderer", asked["params"]["url"]])))
            client.sendall((json.dumps({"id": asked["id"], "result": {}}) + "\n").encode())
if os.path.exists(data + "/ArdiaControl.sock"):
    os.unlink(data + "/ArdiaControl.sock")
server = socket.socket(socket.AF_UNIX)
server.bind(data + "/ArdiaControl.sock")
server.listen()
threading.Thread(target=control, args=(server,), daemon=True).start()
send("app_launched")
if bug != "forgets-the-daily-count":
    once = "" if bug == "gives-the-daily-count-no-id" else str(uuid.uuid4())
    about = {"crash_signal": "SIGSEGV"} if bug == "tells-of-the-crash-in-the-daily-count" else {}
    send("daily_active", uuid=once, distinct_id=state["installId"] if bug == "names-the-install-in-the-daily-count" else str(uuid.uuid4()) if bug == "gives-the-daily-count-another-id" else once, **about)
if bug == "sends-something-unreadable":
    urllib.request.urlopen(urllib.request.Request(os.environ["ARDIA_TEST_TELEMETRY_ENDPOINT"], b"\x1f\x8bnot json"))
if bug == "uploads-elsewhere":
    urllib.request.urlopen(urllib.request.Request(os.environ["ARDIA_TEST_TELEMETRY_ENDPOINT"].replace("/otel/v1/logs", "/upload"), b"{}"))
if bug == "sends-an-empty-envelope":
    urllib.request.urlopen(urllib.request.Request(os.environ["ARDIA_TEST_TELEMETRY_ENDPOINT"], b'{"event": "app_launched"}'))
if bug == "asks-in-another-way":
    try:
        urllib.request.urlopen(urllib.request.Request(os.environ["ARDIA_TEST_TELEMETRY_ENDPOINT"], method="HEAD"))
    except OSError:
        pass
if bug == "says-a-wrong-length":
    address = os.environ["ARDIA_TEST_TELEMETRY_ENDPOINT"].split("/")
    with socket.create_connection(tuple(address[2].split(":")), 5) as raw:
        raw.sendall(b"POST /otel/v1/logs HTTP/1.1\r\nHost: x\r\nContent-Length: many\r\nConnection: close\r\n\r\n")
        raw.recv(100)
if bug == "asks-for-something-else":
    urllib.request.urlopen(os.environ["ARDIA_TEST_TELEMETRY_ENDPOINT"].replace("/otel/v1/logs", "/hello")).read()
try:
    socket.getaddrinfo("updates.example.com", 443)
except OSError:
    pass
if broken:
    os._exit(1)
folders = [dumps] if bug != "reads-other-folders" else glob.glob(os.environ["HOME"] + "/*/Chromium/Ardia Crash Reports")
for dump in [d for folder in folders for d in sorted(glob.glob(folder + "/*.dmp"))]:
    if os.path.getmtime(dump) * 1000 <= state["crashCursor"] and bug != "ignores-cursor":
        continue
    process, name = os.path.basename(dump).split("-")[:2]
    frames = [{"image_offset": "0x1"}, {}, {}] if bug == "names-no-image" else [{"module": "libardia app.so", "image_offset": f"0x{n}000", "in_app": True} for n in (1, 2, 3)]
    version = "0.0.1" if bug == "wrong-version" else "9.9.9"
    where = data if bug == "leaks-path" else ""
    again = {"uuid": str(uuid.uuid4())} if bug == "repeats-the-same-report" else {}
    for _ in range(2 if bug in ("sends-twice", "repeats-the-same-report") else 1):
        send("$exception", source="native_crash", crash_process=process, crash_signal=name, crashed_version=version, note=where,
             crash_images=json.dumps([{"uuid": "ab" * 20} if bug == "names-no-image" else {"name": "libardia app.so", "uuid": "ab" * 20}]), **again, **{"$exception_list": "not json" if bug == "sends-broken-frames" else json.dumps([{"stacktrace": {"frames": frames}}])})
state["crashCursor"] = int(time.time() * 1000) + 1
if state["sharing"] and bug != "forgets":
    json.dump(state, open(data + "/telemetry.json", "w"))
pause()
`;

function runFake(t, bug, cases, machine = null) {
  const dir = mkdtempSync(join(tmpdir(), "ardia-crash-fake-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const app = join(dir, "build/lib/ardia");
  mkdirSync(app, { recursive: true });
  writeFileSync(join(app, "ardia"), FAKE);
  writeFileSync(join(app, "ardia-launch"), '#!/usr/bin/env bash\nexec "$(dirname "$0")/ardia" "$@"\n');
  writeFileSync(join(app, "bug"), bug);
  for (const name of ["ardia", "ardia-launch"]) chmodSync(join(app, name), 0o755);
  const release = join(dir, `Ardia-9.9.9-linux-${process.arch}.tar.xz`);
  assert.equal(spawnSync("tar", ["-cJf", release, "-C", join(dir, "build"), "."]).status, 0);
  writeFileSync(`${release}.sha256`, createHash("sha256").update(readFileSync(release)).digest("hex"));
  mkdirSync(join(dir, "bin"));
  writeFileSync(join(dir, "bin/curl"), `#!/usr/bin/env bash\nwhile [ $# -gt 1 ]; do if [ "$1" = -o ]; then to=$2; fi; shift; done\ncp "${dir}/$(basename "$1")" "$to"\n`);
  chmodSync(join(dir, "bin/curl"), 0o755);
  const out = join(dir, "out");
  const renamed = machine ? ["unshare", "--uts", "bash", "-c", 'hostname "$1"; shift; exec "$@"', "renamed", machine] : [];
  const args = ["-n", ...renamed, "env", `PATH=${join(dir, "bin")}:${process.env.PATH}`, "bash", script, "--version", "9.9.9", "--out", out, "--no-install", "--repeat", "1", "--settle", "2", "--patience", "20", "--cases", cases];
  return new Promise((resolve) => {
    const child = spawn("sudo", args, { stdio: ["ignore", "pipe", "pipe"] });
    let text = "";
    for (const stream of [child.stdout, child.stderr]) stream.on("data", (chunk) => (text += chunk));
    child.on("close", (status) => {
      const written = join(out, "results.json");
      resolve({ status, text, results: existsSync(written) ? JSON.parse(readFileSync(written, "utf8")).results : null });
    });
  });
}

test("the help and the refusals work anywhere", () => {
  const run = (...args) => spawnSync("bash", [script, ...args], { encoding: "utf8" });
  assert.match(run("--help").stdout, /sudo bash crash-report-test\.sh --version/);
  for (const [args, problem] of [[[], /--version needs/], [["--version", "1.2.3; id"], /--version needs/], [["--nope"], /unknown option/], [["--version"], /needs a value/]]) {
    const refused = run(...args);
    assert.equal(refused.status, 2);
    assert.match(refused.stderr, problem);
  }
});

test("root never reads the settings the app can replace", () => {
  assert.doesNotMatch(readFileSync(script, "utf8"), /open\(f"\{(?:path|self\.home|lab\.home)\}[^"]*\.json"\)/);
});

describe("with a made-up app", { concurrency: 4, skip: !linux }, () => {
  test("an app that reports each crash once passes every case", async (t) => {
    const { status, text, results } = await runFake(t, "none", "on,abort,page,off,later,other");
    assert.equal(status, 0, text);
    assert.deepEqual(results.map(({ state }) => state), Array(6).fill("PASS"));
    const named = Object.fromEntries(results.map((result) => [result.case, result.report]));
    assert.equal(named.on.crash_signal, "SIGSEGV");
    assert.equal(named.page.crash_process, "renderer");
    assert.match(text, /Hosts looked up with sharing off: updates\.example\.com\n/);
  });

  for (const machine of ["FAIL", "case"]) {
    test(`a machine named ${machine} doesn't change the verdict`, async (t) => {
      const { status, text, results } = await runFake(t, "forgets", "on", machine);
      assert.equal(status, 1, text);
      assert.match(text, /^FAIL +on /m);
      assert.equal(results[0].state, "FAIL");
    });
  }

  test("an app that plants a link where its next folder goes gets nothing of root's", async (t) => {
    const target = join("/var/tmp", `ardia-planted-${process.pid}`);
    assert.equal(spawnSync("sudo", ["-n", "mkdir", "-m", "755", target]).status, 0);
    t.after(() => spawnSync("sudo", ["-n", "rm", "-r", target]));
    const { status, text } = await runFake(t, `plants-a-link ${target}`, "other");
    assert.notEqual(status, 0, text);
    assert.match(text, /couldn't write its own folder/);
    assert.equal(statSync(target).uid, 0);
    assert.deepEqual(readdirSync(target), []);
  });

  for (const [bug, name, problem] of [
    ["sends-twice", "on", /2 crash reports after the next start/],
    ["repeats-the-same-report", "on", /2 crash reports after the next start/],
    ["forgets", "on", /2 crash reports after a third start/],
    ["no-dump", "on", /0 dumps after SIGSEGV/],
    ["no-dump", "page", /0 dumps after the page crashed/],
    ["dump-on-quit", "on", /a normal quit left a crash dump/],
    ["breaks-after-a-quit", "on", /a normal quit left a crash dump; the browser process wasn't running/],
    ["wrong-version", "on", /crashed version 0\.0\.1/],
    ["reports-at-once", "on", /a crash report arrived before the next start/],
    ["sends-broken-frames", "on", /the report's frames or images can't be read/],
    ["leaks-path", "on", /the home folder was sent/],
    ["sends-when-off", "off", /sent with sharing off: .*app_launched/],
    ["forgets-the-daily-count", "off", /the anonymous daily count never arrived/],
    ["names-the-install-in-the-daily-count", "off", /the install ID was sent with sharing off/],
    ["tells-of-the-crash-in-the-daily-count", "off", /carried more than it may: crash_signal/],
    ["writes-beside-the-daily-count", "off", /carried something beside its fields/],
    ["gives-the-daily-count-no-id", "off", /carried no ID/],
    ["says-a-wrong-length", "off", /requests couldn't be read/],
    ["names-no-image", "on", /no frame points into an image/],
    ["gives-the-daily-count-another-id", "off", /or one that isn't its own/],
    ["sends-something-unreadable", "off", /[12] requests couldn't be read/],
    ["uploads-elsewhere", "off", /requests couldn't be read or went to another path/],
    ["sends-an-empty-envelope", "off", /requests couldn't be read/],
    ["asks-in-another-way", "off", /requests couldn't be read/],
    ["asks-for-something-else", "off", /requests couldn't be read or went to another path/],
    ["ignores-cursor", "later", /1 crash reports for a crash from before sharing/],
    ["reads-other-folders", "other", /1 crash reports from another data folder/],
  ]) {
    test(`an app that ${bug.replaceAll("-", " ")} fails the ${name} case`, async (t) => {
      const { status, text, results } = await runFake(t, bug, name);
      assert.equal(status, 1, text);
      assert.doesNotMatch(JSON.stringify(results), /\/var\/tmp\/ardia-crash-test|ardiacrash\d/);
      assert.match(text, problem);
    });
  }
});
