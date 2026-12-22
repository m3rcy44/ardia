import assert from "node:assert/strict";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import { launchAndQuit } from "./launch-and-quit.mjs";

const fakeApp = (exit) => `
import net from "node:net";
import { writeFileSync } from "node:fs";
const server = net.createServer((socket) => {
  let text = "";
  socket.on("data", (chunk) => {
    text += chunk;
    for (let end = text.indexOf("\\n"); end >= 0; end = text.indexOf("\\n")) {
      const { id, method } = JSON.parse(text.slice(0, end));
      text = text.slice(end + 1);
      socket.write(JSON.stringify({ id, ok: true, result: method === "status" ? { started: true, windows: 1, engine: "linux" } : {} }) + "\\n");
      if (method === "quit") {
        writeFileSync(process.env.ARDIA_DATA_DIR + "/quit", process.env.ARDIA_BACKGROUND + " " + process.env.HOME + " " + process.env.XDG_CONFIG_HOME);
        setTimeout(() => process.exit(${exit}), 20);
      }
    }
  });
});
server.listen(process.env.ARDIA_DATA_DIR + "/ArdiaControl.sock");
`;

async function withApp(exit, work) {
  const root = mkdtempSync(join(tmpdir(), "laq-"));
  try {
    const runtime = join(root, "app/lib/ardia");
    mkdirSync(runtime, { recursive: true });
    writeFileSync(join(runtime, "ardia"), "#!/bin/sh\n");
    chmodSync(join(runtime, "ardia"), 0o755);
    writeFileSync(join(runtime, "libardia_app.so"), "");
    writeFileSync(join(root, "fake.mjs"), fakeApp(exit));
    const launch = (options, launcher, env) => ({ command: process.execPath, args: [join(root, "fake.mjs")], env });
    await work({ app: join(root, "app"), data: join(root, "data"), wayland: false, limit: 10_000, launch });
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test("it opens the app hidden on the data folder, seeds only an empty one, and quits it", () =>
  withApp(0, async (options) => {
    await launchAndQuit(options);
    assert.equal(readFileSync(join(options.data, "quit"), "utf8"), `1 ${options.data}/home ${options.data}/home/.config`);
    const session = join(options.data, "session.json");
    assert.ok(existsSync(session));
    writeFileSync(session, "kept");
    rmSync(join(options.data, "ArdiaControl.sock"), { force: true });
    await launchAndQuit(options);
    assert.equal(readFileSync(session, "utf8"), "kept");
  }));

test("a launch that ends badly fails", () =>
  withApp(3, async (options) => {
    await assert.rejects(launchAndQuit(options), /didn't quit cleanly \(code=3/);
  }));

test("an old package is refused before it could open the person's own profile", () =>
  withApp(0, async (options) => {
    rmSync(join(options.app, "lib/ardia/libardia_app.so"));
    await assert.rejects(launchAndQuit(options), /would open your own profile/);
    assert.equal(existsSync(join(options.data, "quit")), false);
  }));

test("a program that can't be started is an error, not a crash", () =>
  withApp(0, async (options) => {
    await assert.rejects(launchAndQuit({ ...options, launch: (_, launcher, env) => ({ command: "/no/such/program", args: [], env }) }), /couldn't be started/);
  }));
