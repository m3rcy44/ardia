import { serviceOf } from "./tripwire-services.mjs";

const plumbing = [
  /^<?&?(mut )?(std|core|alloc|parking_lot|parking_lot_core|lock_api|rustix|libc|nix|polling|calloop|async_task|futures\w*|once_cell|serde_json|tempfile|log|backtrace|gimli|hashbrown)(\[[0-9a-f]+\])?::/,
  /^<.* as (std|core|alloc)::/,
  /^__(rust|rustc|libc|GI)_/,
  /^(clone3?|start_thread|_start|__libc_start\w*)$/,
];
const moduleOnly = /\+0x[0-9a-f]+$/;
const ours = /(^|[<& ])(ardia_\w+|gpui\w*)(\[[0-9a-f]+\])?::/;

const isPlumbing = (name) => plumbing.some((pattern) => pattern.test(name));
const compilerMade = /( \[clone [^\]]*\]|\.llvm\.\d+|\.[0-9a-f]{32}|\.cfi)+/g;
const steady = (name) => name.replace(compilerMade, "").replace(moduleOnly, "").replace(/(::\{\{closure\}\}|::\{closure#\d+\}|\{\{vtable\.shim\}\})+$/g, "");

const loop = /^(ardia_app_host::|<ardia_app_host::)/;
const generic = /^<gpui::/;

export function isIdle({ kind, stack }) {
  const known = stack.filter(({ guessed }) => !guessed);
  const turn = known.findIndex(({ name }) => name === "g_main_context_iteration");
  const inGlib = ({ name, module }) => (module ? /^libglib-/.test(module) : /^g_/.test(name));
  return kind === "poll" && turn >= 0 && known[turn + 1]?.name === "base::MessagePumpGlib::Run(base::MessagePump::Delegate*)" && known.slice(0, turn).every(inGlib);
}

const ardia = /^(ardia|libardia_app.*)$/;
const plainLibrary = (module) => module.replace(/\.(so|dylib)\b.*$/, ".$1").replace(/-\d.*\.so$/, ".so");

const outsideName = ({ name, module }) => (module && module !== "?" && !ardia.test(module) ? plainLibrary(module) : name);

export function siteOf(stack) {
  const known = stack.filter(({ guessed }) => !guessed);
  const own = known.map(({ name }) => name).filter((name) => ours.test(name) && !isPlumbing(name));
  const first = known.find((frame) => !isPlumbing(frame.name) && (frame.module || !moduleOnly.test(frame.name))) ?? known[0] ?? stack[0];
  const nearest = own[0] ?? (first ? outsideName(first) : "?");
  const app = own.find((name) => /^<?ardia_/.test(name) && !loop.test(name) && !generic.test(name));
  return app && steady(app) !== steady(nearest) ? `${steady(nearest)} < ${steady(app)}` : steady(nearest);
}

const leftOut = [
  { kind: "lock", in: /./, why: "a lock is noted only when another thread happened to hold it" },
  { kind: "file", in: /^ardia_profile::platform::freeze::platform::reading$/, why: "the freeze watcher reads /proc/stat only after a turn that was slow" },
  { kind: "sleep", in: /^ardiacore::linux_hand_off::GuardProfile\(/, why: "a second launch retries only while the first one hasn't answered yet" },
  { kind: "file", in: /./, on: /^\/memfd:/, why: "a file that exists only in memory never waits for a disk" },
  { kind: "poll", in: /X11NativeViews>::(view_destroyed$|parent_of < ardia_ui::window::native_views::release$)/, why: "the engine destroys a closed page's window either before or after we let go of it" },
  { kind: "pipe", in: /^base::MessagePumpGlib::ScheduleWork\(\)$/, why: "the message loop wakes itself only when it isn't awake already" },
];

export const whyLeftOut = (wait) => leftOut.find((rule) => rule.kind === wait.kind && rule.in.test(siteOf(wait.stack)) && (!rule.on || rule.on.test(wait.target)))?.why;

export function lineOf(wait) {
  return [wait.service ?? serviceOf(wait), wait.kind, siteOf(wait.stack)].join("\t");
}

export function listOf(waits) {
  const lines = new Map();
  for (const wait of waits) {
    if (isIdle(wait) || whyLeftOut(wait)) continue;
    const line = lineOf(wait);
    const held = lines.get(line) ?? { count: 0 };
    held.count += wait.count;
    lines.set(line, held);
  }
  return lines;
}

export function compareRuns(lists) {
  const all = [...new Set(lists.flatMap((list) => [...list.keys()]))].sort();
  const rows = all.map((line) => ({ line, counts: lists.map((list) => list.get(line)?.count ?? 0) }));
  return {
    always: rows.filter(({ counts }) => counts.every((count) => count > 0)),
    sometimes: rows.filter(({ counts }) => counts.some((count) => count === 0)),
  };
}

export function readBaseline(text) {
  const lines = text.split("\n").filter(Boolean);
  const sorted = [...new Set(lines)].sort();
  if (lines.join("\n") !== sorted.join("\n")) throw new Error("the baseline must be sorted, with each line once");
  return new Set(lines);
}

export function checkBaseline(baseline, list) {
  return {
    added: [...list.keys()].filter((line) => !baseline.has(line)).sort(),
    gone: [...baseline].filter((line) => !list.has(line)).sort(),
  };
}
