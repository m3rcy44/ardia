# Sync verification

From the repository root, use Kani 0.68.0 with an isolated target. Keep unwinding assertions enabled.

```sh
export CARGO_TARGET_DIR="$PWD/target/kani-sync" RUSTC_WRAPPER=''
cargo kani -p ardia-sync-merge -p ardia-sync-protocol --target-dir "$CARGO_TARGET_DIR" --output-format terse -j 3
RUSTFLAGS='--edition=2024 -Copt-level=1' kani --target-dir "$CARGO_TARGET_DIR" --output-format terse crates/ardia-sync/src/owner_check/grant.rs
RUSTFLAGS='--edition=2024 -Copt-level=1' kani --target-dir "$CARGO_TARGET_DIR" --output-format terse crates/ardia-app/src/bookmark_merge/fragment.rs
```

The ten Cargo proofs cover the stamp transition, record selection and ties, sequence decoding, two queued sequence numbers, tombstone age, byte-sized chunk coordinates, base-62 midpoints, history expiry and four ASCII seal bytes. The join proof checks commutativity, associativity and idempotence on three writes from two devices. Each write independently takes one of three ordered stamp suffixes, including ties, a boolean value or a deletion, and a symbolic 64-bit sequence number. The harness omits the identical stamp prefix. An origin identifies one immutable log. The tie proof uses a full stamp and checks deletion priority and sequence order. Both omit teardown.

## Deterministic replay

```sh
scripts/agent/run -- cargo test -p ardia-sync-merge --test simulation -- --nocapture
```

Seed `0x5eed3651` schedules 10,000 edits across five replicas with independent clocks. The in-memory transport lists files through `ardia-sync-core`. It withholds one direction of a link, drops individual deliveries, reorders and duplicates messages, and interrupts writes both after journal persistence and after upload. Each crash discards volatile state and replays the serialized journal over the preceding checkpoint.

The test compares canonical records, origins, version vectors and remaining gaps with an independent maximum-stamp calculation after healing and again after full replay. It checks that stale data cannot replace a deletion and that visible tab and group paths agree on each live group's parent. Concurrent moves can form cycles. Each cycle member becomes a root and keeps its descendants. A newer edit can explicitly re-create a deleted key.

The simulation keeps the logs available and stays within tombstone retention. It exercises shared merge code and the desktop group path resolver, excluding native UI adapters, real storage and network timing. See [compaction limits](../../packages/sync/sync.md#compaction) for late writes after collection.

## Every order of clean-up

```sh
scripts/agent/run -- cargo test -p ardia-sync-merge --test prune_interleavings -- --nocapture
```

This test removes files. It runs the shipped `flush`, `pull` and `compact` through every order of a few steps on a folder in memory: write, read the whole folder or one more file from an old listing, write a snapshot, clean up with or without one, crash before or during the removals, and wait an hour. Each removal is its own step, so other devices can act in between. Four walks cover two keys, a deletion that passes its 45-day limit once every device has it, a key added again after its deletion, and three devices. Each allows two or three writes and two snapshots.

In every state a new device reads only the files that are left and must hold the newest of all published writes. So must each device after it reads the whole folder. A file may only go when the files left still hold every write, and no device may go back to an older record. A failure prints the shortest order of steps that causes it.

A snapshot can happen at any moment, so the thresholds in `compaction_due` aren't tested. A device away for longer than the deletion limit is out of scope (#12484), and so are failed uploads and size limits.

Two standalone proofs use the production modules directly. They cover revocation during one pending owner check and two ASCII bytes following a fragment delimiter. Native tests cover prompt callbacks, vault read outcomes and bookmark imports.

```sh
scripts/agent/run -- cargo test -p ardia-sync-merge -p ardia-sync-protocol -p ardia-sync -p ardia-mobile-sync
scripts/agent/run -- cargo test -p ardia-app --lib bookmark_merge
```

The native suites enumerate short delivery histories, repeated and reordered chunks, gap closure by logs or snapshots, profile retirement, and boundary values for wide counters and clocks. They also exercise serialization and the complete clock, ordering and merge paths. The proofs exclude OS prompts, filesystem scheduling and network delivery.
