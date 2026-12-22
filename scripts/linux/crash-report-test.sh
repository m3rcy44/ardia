#!/usr/bin/env bash
set -euo pipefail

HELP='Crashes a published Linux Ardia for real and checks that each crash becomes exactly one right report.

  sudo bash crash-report-test.sh --version 0.2.53-nightly.5
  ssh <machine> "sudo bash -s -- --version 0.2.53-nightly.5" < scripts/linux/crash-report-test.sh

Works on a bare Ubuntu 22.04 or later (x64 or arm64): installs what it needs, downloads the release, checks its sha256
and runs every case at once under Xvfb. The app runs as a throwaway user, with its own unlocked
keyring, in a network namespace that has only a loopback address, so nothing can reach the real collector. It gets a local receiver instead. Without that namespace it refuses to run.

  --version V    the published release to test
  --out DIR      where the results go (default ./crash-report-results)
  --patience SECS  how long a start or a report may take (default 90)
  --repeat N     runs of each case (default 2)        --settle SECS  how long "no report" is watched (default 60)
  --cases A,B    only these cases                     --no-install   skip apt
  --setuid-sandbox  leave out the AppArmor profile an install adds, so Ubuntu 24.04 falls back to the older sandbox
                    and make the sandbox helper of the release setuid root
                    (known gap: a page crash leaves no dump there, so the page case fails, #14135)

Cases: on (a crash gives one report, and none again later), abort (SIGABRT), page (a page crashes itself), off (sharing off gives
none, and nothing but the anonymous daily count), later (sharing turned on after the crash gives none for it), other (another data folder never sends it).

What leaves the app is judged by what the receiver gets, never by the log the app keeps: an unreadable upload, or any request to
another path, fails the case. A stand-in name server lists every host the app looks up, with sharing off and in the other cases.

Prints a table and writes results.json with the checked fields only. Crash dumps, the user, the profile and the working
folder are deleted at the end; installed packages stay. Exits 0 when all pass, 1 when one fails, 3 when a case could not be run.'

die() { echo "error: $*" >&2; exit 2; }

install_packages() {
  local wanted=() name
  export DEBIAN_FRONTEND=noninteractive NEEDRESTART_SUSPEND=1
  apt-get update -qq
  for name in apparmor ca-certificates curl xz-utils python3 iproute2 util-linux xvfb xauth dbus dbus-x11 gnome-keyring procps \
    libvulkan1 mesa-vulkan-drivers libgl1-mesa-dri libegl1 fonts-dejavu-core libnss3 libnspr4 libatk1.0-0t64 \
    libatk-bridge2.0-0t64 libatspi2.0-0t64 libcups2t64 libdbus-1-3 libx11-6 libx11-xcb1 libxcb1 libxcb-xinput0 \
    libxcb-xkb1 libxcomposite1 libxcursor1 libxdamage1 libxext6 libxfixes3 libxi6 libxinerama1 libxrandr2 libxtst6 \
    libxkbcommon0 libxkbcommon-x11-0 libwayland-client0 libwayland-cursor0 libwayland-egl1 libfontconfig1 \
    libfreetype6 libgbm1 libdrm2 libexpat1 libcairo2 libpango-1.0-0 libudev1 libasound2t64 libglib2.0-0t64 \
    libgtk-3-0t64 libsecret-1-0; do
    apt-cache show "$name" >/dev/null 2>&1 || name=${name%t64}
    wanted+=("$name")
  done
  apt-get install -y -qq --no-install-recommends "${wanted[@]}" >"$work/apt.log" 2>&1 || { tail -20 "$work/apt.log" >&2; die "apt couldn't install the packages"; }
}

download() {
  local arch name base
  case "$(uname -m)" in x86_64) arch=x64 ;; aarch64) arch=arm64 ;; *) die "no Ardia for $(uname -m)" ;; esac
  name="Ardia-$version-linux-$arch.tar.xz"
  base="https://github.com/ardia-browser/ardia/releases/download/v$version"
  curl -fsSL --retry 3 -o "$work/$name" "$base/$name"
  curl -fsSL --retry 3 -o "$work/$name.sha256" "$base/$name.sha256"
  [ "$(cut -d' ' -f1 "$work/$name.sha256")" = "$(sha256sum "$work/$name" | cut -d' ' -f1)" ] || die "$name doesn't match its published sha256"
  mkdir "$work/app"
  tar -xJf "$work/$name" -C "$work/app" --no-same-owner
  unlink "$work/$name"
}

cleanup() {
  local status=$?
  trap - EXIT
  if [ -n "$driver" ]; then kill -KILL "$driver" 2>/dev/null || true; fi
  if [ -n "$account" ]; then
    pkill -KILL -u "$account" 2>/dev/null || true
    flock /run/lock/ardia-crash-test userdel "$account" 2>/dev/null || true
  fi
  if [ -n "$profile" ]; then
    apparmor_parser -R "$profile" 2>/dev/null || true
    rm -f -- "$profile"
  fi
  if [ -n "$work" ] && [ -f "$work/.made-by-crash-report-test" ]; then rm -rf -- "${work:?}"; fi
  exit "$status"
}

allow_user_namespaces() {
  [ "$(cat /proc/sys/kernel/apparmor_restrict_unprivileged_userns 2>/dev/null || echo 0)" = 1 ] && [ -f "$(dirname "$launcher")/../../share/apparmor.d/ardia" ] || return 0
  exec 9>/run/lock/ardia-crash-test-profile
  flock -n 9 || die "another crash test is running here"
  if grep -q '^ardia ' /sys/kernel/security/apparmor/profiles; then die "Ardia is installed here, and its AppArmor profile would be replaced: use a machine without it"; fi
  profile=/etc/apparmor.d/ardia-crash-test
  printf 'abi <abi/4.0>,\ninclude <tunables/global>\n\nprofile ardia %s flags=(unconfined) {\n  userns,\n}\n' "$(dirname "$launcher")/ardia" >"$profile"
  apparmor_parser -r "$profile" || die "AppArmor didn't take the profile"
}

main() {
  local out="$PWD/crash-report-results" install=1 launcher older_sandbox=0
  version="" work="" account="" profile="" driver=""
  local pass=()
  while [ $# -gt 0 ]; do
    case "$1" in
      -h | --help) echo "$HELP"; exit 0 ;;
      --no-install) install=0; shift; continue ;;
      --setuid-sandbox) older_sandbox=1; shift; continue ;;
      --version | --out | --repeat | --settle | --patience | --cases) [ $# -gt 1 ] || die "$1 needs a value" ;;
      *) die "unknown option $1 (--help)" ;;
    esac
    case "$1" in
      --version) version=$2 ;;
      --out) out=$2 ;;
      *) pass+=("$1" "$2") ;;
    esac
    shift 2
  done
  [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-nightly\.[0-9]+)?$ ]] || die "--version needs a release such as 0.2.53-nightly.5"
  [ "$(uname -s)" = Linux ] || die "this needs Linux"
  [ "$EUID" = 0 ] || die "run it with sudo: it needs a network namespace and a throwaway user"
  [ "$(df -Pk /var/tmp | awk 'NR==2 {print $4}')" -gt 4000000 ] || die "needs 4 GB free in /var/tmp"
  trap cleanup EXIT
  work=$(mktemp -d /var/tmp/ardia-crash-test.XXXXXX)
  touch "$work/.made-by-crash-report-test"
  chmod 755 "$work"
  if [ "$install" = 1 ]; then echo "Installing packages…"; install_packages; fi
  echo "Downloading $version…"
  download
  launcher=$(find "$work/app" -type f -name ardia-launch | awk 'NR == 1')
  [ -n "$launcher" ] || die "no ardia-launch in the package"
  chown -R root:root "$work/app"
  if [ "$older_sandbox" = 0 ]; then allow_user_namespaces; else chmod 4755 "$(dirname "$launcher")/chrome-sandbox"; fi
  local candidate="ardiacrash$RANDOM$RANDOM"
  flock /run/lock/ardia-crash-test useradd --no-create-home --home-dir "$work/home" --shell /usr/sbin/nologin "$candidate" || die "couldn't make the throwaway user"
  account=$candidate
  install -d -o "$account" -g "$account" -m 700 "$work/home"
  mkdir -p "$out"
  driver >"$work/driver.py"
  echo "Running the cases…"
  local status=0
  echo "nameserver 127.0.0.53" >"$work/resolv.conf"
  { grep -v '^hosts:' /etc/nsswitch.conf || true; echo "hosts: files dns"; } >"$work/nsswitch.conf"
  # shellcheck disable=SC2016
  unshare --net --mount -- bash -ec 'mount --bind "$1" /etc/resolv.conf; mount --bind "$2" /etc/nsswitch.conf; shift 2; ip link set lo up; exec "$@"' \
    bash "$work/resolv.conf" "$work/nsswitch.conf" \
    python3 "$work/driver.py" --launcher "$launcher" --home "$work/home" --account "$account" --version "$version" \
    --out "$out" "${pass[@]}" </dev/null &
  driver=$!
  wait "$driver" || status=$?
  driver=""
  [ -z "${SUDO_UID:-}" ] || chown -R "$SUDO_UID:${SUDO_GID:-$SUDO_UID}" "$out"
  return "$status"
}

driver() {
  cat <<'PY'
import argparse, base64, concurrent.futures, http.server, json, os, pwd, re, secrets, signal, socket, subprocess, threading, time, urllib.parse, urllib.request, uuid

parser = argparse.ArgumentParser()
for name in ("launcher", "home", "account", "version", "out"):
    parser.add_argument(f"--{name}", required=True)
parser.add_argument("--repeat", type=int, default=2)
parser.add_argument("--settle", type=float, default=60)
parser.add_argument("--patience", type=float, default=90)
parser.add_argument("--cases", default="on,abort,page,off,later,other")
options = parser.parse_args()
USER = pwd.getpwnam(options.account)
BUILD_ID = re.compile(r"[0-9a-f]{40}")
OFFSET = re.compile(r"0x[0-9a-f]{1,13}")
OPEN_PAGE = """
import json, socket, sys
control = socket.socket(socket.AF_UNIX)
control.settimeout(20)
control.connect(sys.argv[1])
replies = control.makefile()
for number, (method, params) in enumerate([("hello", {"protocol": 4}), ("new_tab", {"url": sys.argv[2]})], 1):
    control.sendall((json.dumps({"id": number, "method": method, "params": params}) + "\\n").encode())
    while True:
        reply = json.loads(replies.readline())
        if reply.get("id") == number:
            break
    if reply.get("error"):
        sys.exit(1)
"""

DAILY_COUNT = {"event", "uuid", "distinct_id", "$lib", "$lib_version", "$app_name", "$app_version", "$os", "os_major", "arch", "channel", "$environment",
               "$process_person_profile", "$geoip_disable", "first", "daily", "weekly", "monthly", "service.name", "service.version", "deployment.environment"}
RECORD = {"timeUnixNano", "severityNumber", "severityText", "body", "attributes"}
FAULTS = (signal.SIGSEGV, signal.SIGTRAP, signal.SIGILL)
PUT = """
import json, os, sys
path, content = json.load(sys.stdin)
if content is None:
    os.makedirs(path, mode=0o700, exist_ok=True)
else:
    with open(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "w") as file:
        json.dump(content, file)
"""
UNLOCKED = """
if command -v gnome-keyring-daemon >/dev/null; then
  printf throwaway | gnome-keyring-daemon --unlock --components=secrets >/dev/null || exit 70
fi
exec "$@"
"""


class Blocked(Exception):
    pass


def wait_for(ready, seconds, what=None):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        found = ready()
        if found:
            return found
        time.sleep(0.25)
    if what:
        raise Blocked(f"{what} within {seconds:.0f} s")
    return None


def value_of(value):
    kind, inner = next(iter(value.items()))
    return int(inner) if kind == "intValue" else inner


def free_port():
    with socket.create_server(("127.0.0.1", 0)) as server:
        return server.getsockname()[1]


def crash_page(port, token):
    with urllib.request.urlopen(f"http://127.0.0.1:{port}/json/list", timeout=10) as listed:
        page = next((target for target in json.load(listed) if token in target.get("url", "") and target.get("type") == "page"), None)
    if not page:
        raise Blocked("DevTools doesn't list the test page")
    path = urllib.parse.urlsplit(page["webSocketDebuggerUrl"]).path
    ask = json.dumps({"id": 1, "method": "Page.crash"}).encode()
    with socket.create_connection(("127.0.0.1", port), 10) as devtools:
        devtools.sendall(f"GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {base64.b64encode(secrets.token_bytes(16)).decode()}\r\n\r\n".encode())
        answer = b""
        while b"\r\n\r\n" not in answer:
            more = devtools.recv(4096)
            if not more:
                break
            answer += more
        if b" 101 " not in answer.split(b"\r\n")[0]:
            raise Blocked("DevTools refused the connection")
        devtools.sendall(bytes([0x81, 0x80 | len(ask)]) + bytes(4) + ask)
        time.sleep(2)


def private(token=None):
    named = (("the home folder", options.home), ("the user name", options.account), ("the page's address or title", token), ("the machine's name", socket.gethostname()))
    return [(what, re.compile(re.escape(secret) if len(secret) > 5 else rf"(?<![0-9A-Za-z]){re.escape(secret)}(?![0-9A-Za-z])", re.IGNORECASE)) for what, secret in named if secret]


def without(secrets, value):
    if isinstance(value, dict):
        return {key: without(secrets, inner) for key, inner in value.items()}
    if isinstance(value, list):
        return [without(secrets, inner) for inner in value]
    if isinstance(value, str):
        for what, secret in secrets:
            value = secret.sub(f"<{what}>", value)
    return value


class Names:
    def __init__(self):
        self.asked, self.lock = set(), threading.Lock()
        self.socket = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.socket.bind(("127.0.0.53", 53))
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self):
        while True:
            query, sender = self.socket.recvfrom(4096)
            labels, at = [], 12
            while at < len(query) and query[at]:
                labels.append(query[at + 1:at + 1 + query[at]].decode("ascii", "replace"))
                at += 1 + query[at]
            with self.lock:
                self.asked.add(".".join(labels).lower())
            self.socket.sendto(query[:2] + b"\x81\x83" + query[4:6] + bytes(6) + query[12:at + 5], sender)

    def take(self):
        with self.lock:
            asked, self.asked = self.asked, set()
        return without(private(), sorted(asked))


class Receiver:
    def __init__(self):
        self.token = "crashpage" + secrets.token_hex(8)
        self.events, self.records, self.bodies, self.described, self.asked, self.shown, self.unread = [], [], [], set(), 0, 0, 0
        outer = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def answer(self, body, kind):
                self.send_response(200)
                self.send_header("Content-Type", kind)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_GET(self):
                outer.asked += self.path == f"/{outer.token}"
                outer.shown += self.path == f"/{outer.token}/shown"
                outer.unread += self.path not in (f"/{outer.token}", f"/{outer.token}/shown", "/favicon.ico")
                self.answer(f"<title>title{outer.token}</title><img src='/{outer.token}/shown'>".encode(), "text/html")

            def do_POST(self):
                try:
                    body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
                    if self.path != "/otel/v1/logs":
                        raise ValueError("another path")
                    outer.take(body)
                except (ValueError, KeyError, TypeError, AttributeError, StopIteration):
                    outer.unread += 1
                self.answer(b"{}", "application/json")

            do_PUT = do_PATCH = do_POST

            def send_error(self, *problem):
                outer.unread += 1
                super().send_error(*problem)

            def log_message(self, *_):
                pass

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.server.server_address[1]
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def take(self, body):
        self.bodies.append(body)
        resources = json.loads(body)["resourceLogs"]
        events = [{a["key"]: value_of(a["value"]) for a in record["attributes"]} for resource in resources for scope in resource["scopeLogs"] for record in scope["logRecords"]]
        self.described |= {a["key"] for resource in resources for a in resource.get("resource", {}).get("attributes", [])}
        if not events:
            raise ValueError("no events")
        self.events += events
        self.records += [(scope.get("scope"), record) for resource in resources for scope in resource["scopeLogs"] for record in scope["logRecords"]]

    def named(self, name):
        return [event for event in list(self.events) if event.get("event") == name]

    def crashes(self):
        return [e for e in self.named("$exception") if e.get("source") in ("native_crash", "helper_crash")]


def processes():
    found = {}
    for entry in os.listdir("/proc"):
        if entry.isdigit():
            try:
                with open(f"/proc/{entry}/stat") as stat, open(f"/proc/{entry}/cmdline", "rb") as line:
                    fields = stat.read().rsplit(")", 1)[1].split()
                    found[int(entry)] = (int(fields[1]), fields[0], line.read().replace(b"\0", b" ").decode("utf8", "replace"))
            except (OSError, IndexError):
                pass
    return found


class App:
    def __init__(self, lab, folder, *switches):
        self.lab, self.folder = lab, folder
        env = {
            "PATH": "/usr/bin:/bin", "LANG": "C.UTF-8", "HOME": lab.home, "USER": options.account, "LOGNAME": options.account,
            "XDG_RUNTIME_DIR": f"{lab.home}/run", "XDG_CONFIG_HOME": f"{lab.home}/config", "XDG_DATA_HOME": f"{lab.home}/data",
            "XDG_CACHE_HOME": f"{lab.home}/cache", "XDG_SESSION_TYPE": "x11", "DISPLAY": lab.display, "ARDIA_BACKGROUND": "1",
            "ARDIA_DATA_DIR": folder, "ARDIA_TEST_TELEMETRY_ENDPOINT": f"http://127.0.0.1:{lab.receiver.port}/otel/v1/logs",
        }
        command = ["dbus-run-session", "--", "bash", "-c", UNLOCKED, "unlocked", options.launcher, "--no-onboarding", "--ozone-platform=x11", *switches]
        self.child = lab.spawn(command, env)

    def tree(self):
        everything, inside = processes(), {self.child.pid}
        while True:
            more = {pid for pid, (parent, _, _) in everything.items() if parent in inside} - inside
            if not more:
                return {pid: everything[pid][2] for pid in inside if pid in everything and everything[pid][1] != "Z"}
            inside |= more

    def browser(self):
        for pid, line in self.tree().items():
            words = line.split()
            if words and any(w.endswith("/ardia") for w in words[:2]) and "dbus-run-session" not in words[0] and "--type=" not in line:
                return pid
        return None

    def page_processes(self):
        return [pid for pid, line in self.tree().items() if "--type=renderer" in line and "--extension-process" not in line]

    def stop(self, number):
        pid = self.browser()
        if not pid:
            raise Blocked("the browser process wasn't running")
        os.kill(pid, number)
        if not wait_for(lambda: self.browser() != pid, 45):
            raise Blocked(f"the browser was still running 45 s after {signal.Signals(number).name}")
        wait_for(lambda: self.child.poll() is not None, 15)


class Lab:
    def __init__(self, name, number):
        self.home = os.path.join(options.home, f"{name}-{number}")
        self.receiver, self.children, self.problems, self.installs, self.notes, self.choices = Receiver(), [], [], [], {}, {}
        for part in ("", "run", "config", "data", "cache"):
            self.make(os.path.join(self.home, part))
        read, write = os.pipe()
        screen = ["Xvfb", "-displayfd", str(write), "-screen", "0", "1280x1024x24", "-nolisten", "tcp"]
        self.spawn(screen, {"PATH": "/usr/bin:/bin", "HOME": self.home}, pass_fds=(write,))
        os.close(write)
        with os.fdopen(read) as pipe:
            number = pipe.readline().strip()
        if not number:
            raise Blocked("Xvfb didn't start")
        self.display = f":{number}"

    def spawn(self, command, env, **more):
        log = open(os.path.join(os.path.dirname(options.home), f"output-{os.path.basename(self.home)}.log"), "ab")
        child = subprocess.Popen(command, env=env, cwd=self.home, stdin=subprocess.DEVNULL, stdout=log, stderr=log,
                                 start_new_session=True, user=USER.pw_uid, group=USER.pw_gid, extra_groups=[], umask=0o077, **more)
        self.children.append(child)
        return child

    def make(self, path):
        self.write(path, None)

    def write(self, path, content):
        done = subprocess.run(["python3", "-c", PUT], input=json.dumps([path, content]), text=True, env={"PATH": "/usr/bin:/bin"}, cwd="/", check=False,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, user=USER.pw_uid, group=USER.pw_gid, extra_groups=[], umask=0o077)
        if done.returncode:
            raise Blocked("the throwaway user couldn't write its own folder")

    def folder(self, name, sharing):
        path = os.path.join(self.home, name)
        self.make(path)
        now = int(time.time() * 1000)
        self.installs.append(str(uuid.uuid4()))
        self.choices[path] = {
            "version": 2, "sharing": sharing, "installId": self.installs[-1], "epoch": str(uuid.uuid4()) if sharing else None,
            "decidedAt": now - 60000, "askDoneAt": now - 60000, "crashCursor": now - 60000,
        }
        self.write(f"{path}/telemetry.json", self.choices[path])
        window = {"id": "w1", "profileId": "default", "incognito": False, "sidebarOpen": True, "frame": [80, 80, 1080, 720],
                  "createdAt": 1, "tabIds": [], "activeTabIds": {}}
        empty = ("tabs", "groups", "splits", "closedTabs", "closedWindows", "closedGroups", "cleanedTabs")
        self.write(f"{path}/session.json", {
            "version": 2, "profiles": {"default": {"id": "default", "name": "Personal", "color": "#007AFF", "icon": None, "createdAt": 1}},
            "profileOrder": ["default"], "windows": [window], "windowOrder": ["w1"], "focusedWindowId": "w1", **{key: [] for key in empty},
            "settings": {"defaultProfileId": "default", "onboardingCompleted": True, "cliControl": True, "restoreSession": True, "warnBeforeQuitting": False,
                         "warnBeforeClosingWindow": False, "warnBeforeClosingLastTab": False},
        })
        return path

    def share_from_now(self, path):
        self.choices[path].update(sharing=True, epoch=str(uuid.uuid4()), crashCursor=int(time.time() * 1000))
        self.write(f"{path}/telemetry.json", self.choices[path])

    def dumps(self, path):
        return sum(name.endswith(".dmp") for _, _, names in os.walk(f"{path}/Chromium") for name in names)

    def local_launches(self, path):
        lines, folder = [], f"{path}/Telemetry/local"
        for name in os.listdir(folder) if os.path.isdir(folder) else []:
            with open(f"{folder}/{name}", encoding="utf8", errors="replace") as file:
                lines += [json.loads(line) for line in file if line.endswith("}\n")]
        if any(line.get("sent") for line in lines):
            self.problems.append("the local log says something was sent with sharing off")
        return sum(line.get("event") == "app_launched" for line in lines)

    def start(self, path, page=False):
        seen = len(self.receiver.named("app_launched"))
        port = free_port() if page else None
        app = App(self, path, *([f"--remote-debugging-port={port}"] if page else []))
        app.devtools = port
        wait_for(lambda: len(self.receiver.named("app_launched")) > seen, options.patience, "the receiver didn't hear the app start")
        if page:
            control = f"{path}/ArdiaControl.sock"
            wait_for(lambda: os.path.exists(control), options.patience, "the control socket didn't appear")
            address = f"http://127.0.0.1:{self.receiver.port}/{self.receiver.token}"
            opened = subprocess.run(["python3", "-c", OPEN_PAGE, control, address], env={"PATH": "/usr/bin:/bin"}, cwd=self.home, timeout=60, check=False,
                                    stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, user=USER.pw_uid, group=USER.pw_gid, extra_groups=[])
            if opened.returncode:
                raise Blocked("the app refused to open the test page")
            wait_for(lambda: self.receiver.asked, options.patience, "the app didn't ask for the test page")
            wait_for(lambda: self.receiver.shown and app.page_processes(), options.patience, "the test page was sent but didn't load")
        return app

    def start_silent(self, path):
        seen = self.local_launches(path)
        app = App(self, path)
        wait_for(lambda: self.local_launches(path) > seen, options.patience, "the app's own log didn't show it starting")
        return app

    def crash(self, app, number=signal.SIGSEGV):
        before = self.dumps(app.folder)
        app.stop(number)
        made = wait_for(lambda: self.dumps(app.folder) - before, 15) or 0
        self.check(made == 1, f"{made} dumps after {signal.Signals(number).name}, expected 1")

    def quit(self, app):
        before = self.dumps(app.folder)
        app.stop(signal.SIGTERM)
        self.check(self.dumps(app.folder) == before, "a normal quit left a crash dump")

    def check(self, fine, problem):
        if not fine:
            self.problems.append(problem)

    def expect(self, count, when):
        if count:
            wait_for(lambda: self.receiver.crashes(), options.patience)
        time.sleep(options.settle)
        reports = self.receiver.crashes()
        self.check(len(reports) == count, f"{len(reports)} crash reports {when}, expected {count}")

    def judge(self, process, *numbers):
        reports = self.receiver.crashes()
        if not reports:
            return None
        report = reports[0]
        try:
            frames = [dict(frame) for entry in json.loads(report.get("$exception_list") or "[]") for frame in entry.get("stacktrace", {}).get("frames", [])]
            images = [dict(image) for image in json.loads(report.get("crash_images") or "[]")]
        except (ValueError, TypeError, AttributeError):
            self.check(False, "the report's frames or images can't be read")
            return None
        names = [signal.Signals(number).name for number in numbers]
        self.check(report.get("crash_process") == process, f"process {report.get('crash_process')}, expected {process}")
        self.check(any(name in str(report.get("crash_signal")) for name in names), f"signal {report.get('crash_signal')}, expected {' or '.join(names)}")
        crashed = report.get("crashed_version")
        self.check(crashed == options.version or (process != "browser" and not crashed), f"crashed version {crashed}, expected {options.version}")
        self.check(len(frames) >= 3, f"only {len(frames)} frames")
        self.check(any(BUILD_ID.fullmatch(str(image.get("uuid"))) for image in images), "no Linux build ID in crash_images")
        known = {image["name"] for image in images if image.get("name") and BUILD_ID.fullmatch(str(image.get("uuid")))}
        self.check(any(f.get("module") in known and OFFSET.fullmatch(str(f.get("image_offset"))) for f in frames), "no frame points into an image with a build ID")
        fields = {key: report.get(key) for key in ("crash_process", "crash_signal", "crash_subtype", "crashed_version", "crashed_engine_version", "crash_uptime_s")}
        return {**fields, "crash_images": images, "frames": [{key: f.get(key) for key in ("module", "image_offset", "in_app")} for f in frames], "bytes": len(json.dumps(report))}

    def privacy(self):
        self.check(not self.receiver.unread, f"{self.receiver.unread} requests couldn't be read or went to another path")
        sent = b"\n".join(self.receiver.bodies)
        for what, secret in private(self.receiver.token):
            self.check(not secret.search(sent.decode("utf8", "replace")), f"{what} was sent")

    def close(self):
        for child in reversed(self.children):
            try:
                os.killpg(child.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        self.receiver.server.shutdown()


def case_on(lab, number=signal.SIGSEGV):
    path = lab.folder("a", True)
    lab.crash(lab.start(path), number)
    lab.check(not lab.receiver.crashes(), "a crash report arrived before the next start")
    again = lab.start(path)
    lab.expect(1, "after the next start")
    lab.quit(again)
    third = lab.start(path)
    lab.expect(1, "after a third start")
    lab.quit(third)
    return lab.judge("browser", number)


def case_page(lab):
    path = lab.folder("a", True)
    app = lab.start(path, page=True)
    browser, before, pages = app.browser(), lab.dumps(path), set(app.page_processes())
    crash_page(app.devtools, lab.receiver.token)
    crashed = time.monotonic()
    ended = wait_for(lambda: pages - set(app.page_processes()), 60)
    lab.check(ended, "the page's process was still there 60 s after it crashed")
    lab.notes["page_ended_after_s"] = round(time.monotonic() - crashed + 2) if ended else None
    made = wait_for(lambda: lab.dumps(path) - before, 15) or 0
    lab.check(made == 1, f"{made} dumps after the page crashed, expected 1")
    lab.check(app.browser() == browser, "the browser went down with its page")
    lab.quit(app)
    lab.start(path)
    lab.expect(1, "after the next start")
    return lab.judge("renderer", *FAULTS)


def case_off(lab):
    path = lab.folder("a", False)
    lab.crash(lab.start_silent(path))
    lab.start_silent(path)
    lab.expect(0, "with sharing off")
    lab.local_launches(path)
    lab.check(wait_for(lambda: lab.receiver.named("daily_active"), options.patience), "the anonymous daily count never arrived")
    sent = sorted({str(event.get("event")) for event in lab.receiver.events} - {"daily_active"})
    lab.check(not sent, f"sent with sharing off: {', '.join(sent)}")
    daily = lab.receiver.named("daily_active")
    more = sorted((lab.receiver.described.union(*daily)) - DAILY_COUNT)
    lab.check(not more, f"the daily count carried more than it may: {', '.join(more)}")
    lab.check(all(scope == {"name": "ardia.analytics"} and set(record) <= RECORD and record.get("body") == {"stringValue": "daily_active"} for scope, record in lab.receiver.records),
              "the daily count carried something beside its fields")
    lab.check(all(event.get("uuid") and event.get("distinct_id") == event.get("uuid") for event in daily), "the daily count carried no ID, or one that isn't its own")
    lab.check(not any(install.encode() in body for install in lab.installs for body in lab.receiver.bodies), "the install ID was sent with sharing off")


def case_later(lab):
    path = lab.folder("a", False)
    lab.crash(lab.start_silent(path))
    lab.share_from_now(path)
    lab.start(path)
    lab.expect(0, "for a crash from before sharing was on")


def case_other(lab):
    lab.crash(lab.start(lab.folder("a", True)))
    lab.start(lab.folder("b", True))
    lab.expect(0, "from another data folder")


CASES = {"on": case_on, "abort": lambda lab: case_on(lab, signal.SIGABRT), "page": case_page, "off": case_off, "later": case_later, "other": case_other}


def run(name, number):
    lab, began = None, time.monotonic()
    result = {"case": name, "run": number, "state": "BLOCKED", "problems": [], "report": None}
    try:
        lab = Lab(name, number)
        result["report"] = CASES[name](lab)
        result["notes"] = lab.notes
        lab.privacy()
        result["problems"] = lab.problems
        result["state"] = "FAIL" if lab.problems else "PASS"
    except Exception as problem:
        text = str(problem) if isinstance(problem, Blocked) else f"{type(problem).__name__}: {problem}"
        found = lab.problems if lab else []
        result["state"] = "FAIL" if found else "BLOCKED"
        result["problems"] = found + [text.replace(options.home, "<home>").replace(options.account, "<user>")]
    finally:
        if lab:
            lab.close()
    result["seconds"] = round(time.monotonic() - began)
    for part in ("problems", "report"):
        result[part] = without(private(lab.receiver.token if lab else None), result[part])
    return result


wanted = [name for name in options.cases.split(",") if name]
unknown = [name for name in wanted if name not in CASES]
if unknown or not wanted or options.repeat < 1:
    raise SystemExit(f"unknown cases: {', '.join(unknown) or 'none given'}")
if [name for _, name in socket.if_nameindex()] != ["lo"]:
    raise SystemExit("refusing to run: this network namespace has more than a loopback address")
jobs = [(name, number) for number in range(1, options.repeat + 1) for name in wanted]
names, results, hosts = Names(), [], {}
for when, some in (("with sharing off", [j for j in jobs if j[0] == "off"]), ("in the other cases", [j for j in jobs if j[0] != "off"])):
    if some:
        with concurrent.futures.ThreadPoolExecutor(max(1, min(len(some), (os.cpu_count() or 2) // 2))) as pool:
            results += pool.map(lambda job: run(*job), some)
        hosts[when] = names.take()
with open(os.path.join(options.out, "results.json"), "w") as file:
    json.dump({"version": options.version, "machine": os.uname().machine, "hosts": hosts, "results": results}, file, indent=2)
for result in results:
    print(f"{result['state']:7}  {result['case']:6} run {result['run']}  {result['seconds']:4} s  {'; '.join(result['problems'] + [f'{key} {value}' for key, value in result.get('notes', {}).items()])}")
for when, asked in hosts.items():
    print(f"Hosts looked up {when}: {', '.join(asked) or 'none'}")
states = {result["state"] for result in results}
raise SystemExit(1 if "FAIL" in states else 3 if "BLOCKED" in states else 0)
PY
}

main "$@"
