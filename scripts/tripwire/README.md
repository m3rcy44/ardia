# Main-thread tripwire

Records every blocking call a program's main thread enters: files, flushes, sockets, processes, conditions, semaphores and locks. A freeze found by timing depends on luck. A blocking call is entered on every run, so it can be found by looking once.

The recorder is a small library loaded from outside (`LD_PRELOAD`). The program isn't rebuilt or changed. Each call is written to a shared file **before** it starts, so another process can read what a stuck program is waiting for. Before that, it asks the kernel only for what it already has in memory, so a stuck network drive can't hang the recorder itself. It works on Linux. macOS and Windows have no recorder yet.

**It is for tests only.** No build or packaging script names it, and `scripts/linux/main-thread-waits.sh` fails when a package holds any part of it.

## Use it

- `scripts/ci/tripwire.mjs --help`: `run` a command under the recorder, `report` the ranked list with names, `count` the waits below a function, `compare` runs, `check` a list against a baseline.
- `scripts/ci/tripwire.mjs selftest` proves on this machine that every kind of call is seen, with its stack and in order.
- `scripts/linux/main-thread-waits.sh` runs the packaged Linux app and compares its list with `baseline-<display>.txt`. The Linux workflow runs it after the smoke test, on pushes to main that build the package and on pull requests that change the recorder. For now it only prints.
- `scripts/ci/tripwire.mjs unwatched LIBRARY` names calls that may block and that the recorder doesn't watch. Release builds use older names for some file checks (`__fxstatat`), so run it on the build you record.

## Read the results

- `check` compares which waits were entered, never how long they took. `times` ranks them by time, with the longest one, the count and the second each first happened in. Use times to choose what to fix, on one machine, never in a test.
- A call's time includes the calls made inside it, and the recorder adds a little to each. It adds much more around library loading: graphics setup took 60 ms without it and 190 to 690 ms with it. Before you fix something for speed, time it without the recorder.
- `<display>.txt` is the first launch and use on an empty data folder. `<display>-second-times.txt` is a second launch on the same folder, which is what people have every day.
- `report` needs two sets of symbols: the engine's (`ArdiaCore-…-symbols.tar.xz` on its `engine-…` release) for the browser, and the app's (`Ardia-…-symbols.tar.xz`) for Ardia's own library. Unpack both archives first and give each folder with its own `--symbols`; the archives themselves don't work. Without them those frames stay unnamed, and `report` warns.
- Frames marked `~` are guesses: the engine is built without unwind tables.
- Some waits depend on timing and are left out by name, each with its reason, in `scripts/lib/tripwire-list.mjs`. All locks are among them, so a main thread stuck behind a lock doesn't show in the check.
- The list depends on the installed graphics packages and on an unlocked keyring. Start `scripts/linux/keyring-session` outside the recorder, with fresh `XDG_DATA_HOME` and `XDG_RUNTIME_DIR` folders.
- The baseline only shrinks. When a line is gone, take it out. When a line is new, move the wait off the main thread.
- Waits for our own threads (`own thread`) happen only when that thread is late. A listed one may be absent, and a new one still fails. Locks inside the software graphics driver are left out in six named functions of the renderer, because a different few of them happen on every machine.
- To make a baseline, record one commit on three machines or more and give all the recordings to `check --write`. It refuses when they differ in anything else.
