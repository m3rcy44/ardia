const byTarget = [
  [/dbus|\/bus\b/, "desktop bus"],
  [/X11-unix/, "display server"],
  [/wayland-/, "display server"],
  [/pulse|pipewire/, "sound server"],
  [/keyring/i, "keychain"],
  [/^socket:inet/, "network"],
];

const byKind = {
  file: "disk",
  flush: "disk",
  library: "disk",
  process: "another program",
  dns: "network",
  sleep: "sleep",
  condition: "own thread",
  semaphore: "own thread",
  join: "own thread",
  lock: "own thread",
};

const memoryOnly = /^\/(proc|sys)\/|^\/memfd:|^\/dev\/(shm\/|null|urandom)/;

export function serviceOf({ kind, target = "" }) {
  if ((kind === "file" || kind === "flush") && memoryOnly.test(target)) return "kernel";
  if (kind === "file" || kind === "flush" || kind === "library") return "disk";
  const named = byTarget.find(([pattern]) => pattern.test(target));
  if (named) return named[1];
  return byKind[kind] ?? "other";
}

export function countByService(waits) {
  const counts = new Map();
  for (const wait of waits) {
    const service = serviceOf(wait);
    counts.set(service, (counts.get(service) ?? 0) + wait.count);
  }
  return Object.fromEntries([...counts].sort(([a], [b]) => a.localeCompare(b)));
}
