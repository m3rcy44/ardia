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

const driverLocks = new Set([
  "<gpui_wgpu::fast::globals::DepthTargets>::ensure",
  "<gpui_wgpu::wgpu_atlas::WgpuAtlasTextures as gpui::platform::AtlasBackend>::insert",
  "<gpui_wgpu::wgpu_renderer::WgpuRenderer>::acquire_frame",
  "<gpui_wgpu::wgpu_renderer::WgpuRenderer>::render_acquired",
  "<gpui_wgpu::wgpu_renderer::WgpuRenderer>::update_transparency",
  "<gpui_wgpu::wgpu_renderer::WgpuRendererCore>::create_pipelines_with",
]);

const leftOut = [
  { kind: "lock", in: /./, why: "a lock is noted only when another thread happened to hold it" },
  { kind: "file", in: /^ardia_profile::platform::freeze::platform::(reading$|head::<.*::reading::\{closure#\d+\}>$)/, why: "the freeze watcher reads /proc/stat only after a turn that was slow" },
  { kind: "sleep", in: /^ardiacore::linux_hand_off::GuardProfile\(/, why: "a second launch retries only while the first one hasn't answered yet" },
  { kind: "file", in: /./, on: /^\/memfd:/, why: "a file that exists only in memory never waits for a disk" },
  { kind: "file", in: /./, on: /^\/sys\/(dev\/char|class\/drm|devices\/system\/cpu)\//, why: "which processor and graphics card files are read depends on the machine, and they never wait for a disk" },
  { kind: "file", in: /./, on: /\/mesa_shader_cache(_db)?\//, why: "the graphics driver reads its shader cache on whichever thread builds a pipeline first" },
  ...["condition", "semaphore", "join"].map((kind) => ({ kind, in: /^lib(vulkan_\w+|gallium)\.so$/, why: "the graphics driver waits for its own threads" })),
  { kind: "condition", within: "libvulkan_lvp.so", at: driverLocks, why: "the software graphics driver locks itself while its own threads draw, and we meet that lock only by chance" },
  { kind: "poll", in: /X11NativeViews>::(view_destroyed$|parent_of < ardia_ui::window::native_views::release$)/, why: "the engine destroys a closed page's window either before or after we let go of it" },
  { kind: "pipe", in: /^base::MessagePumpGlib::ScheduleWork\(\)$/, why: "the message loop wakes itself only when it isn't awake already" },
];

const systemLibrary = /^(libc|libpthread|ld-linux[-\w]*)\.so/;

function waitsWithin(stack) {
  const module = stack.find((frame) => !frame.guessed && frame.module && !systemLibrary.test(frame.module))?.module;
  return module && plainLibrary(module);
}

const holds = (rule, wait) =>
  rule.kind === wait.kind &&
  (!rule.in || rule.in.test(siteOf(wait.stack))) &&
  (!rule.at || rule.at.has(siteOf(wait.stack).split(" < ")[0])) &&
  (!rule.within || waitsWithin(wait.stack) === rule.within) &&
  (!rule.on || rule.on.test(wait.target));

export const whyLeftOut = (wait) => leftOut.find((rule) => holds(rule, wait))?.why;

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

const dependsOnTiming = (line) => line.startsWith("own thread\t");

export function agreedLines(lists) {
  const { always, sometimes } = compareRuns(lists);
  const [timed, differing] = [true, false].map((wanted) => sometimes.filter(({ line }) => dependsOnTiming(line) === wanted));
  return { lines: [...always, ...timed].map(({ line }) => line).sort(), differing };
}

export function checkBaseline(baseline, list) {
  const missing = [...baseline].filter((line) => !list.has(line)).sort();
  return {
    added: [...list.keys()].filter((line) => !baseline.has(line)).sort(),
    gone: missing.filter((line) => !dependsOnTiming(line)),
    unseen: missing.filter(dependsOnTiming),
  };
}
