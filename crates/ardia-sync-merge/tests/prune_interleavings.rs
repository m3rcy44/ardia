use ardia_sync_merge::scope::{covered, is_applied};
use ardia_sync_merge::{
    Clock, IndexMap, Listing, Millis, Op, ScopeOptions, ScopeState, SnapshotFile, SyncFile,
    SyncRecord, Transport, TransportError, compact, flush, hlc_wall, parse_sync_file, pull,
};
use serde::Serialize;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;

const NOW: Millis = 1_790_000_000_000;
const HOUR: Millis = 3_600_000;
const DELETION_LIMIT: Millis = 45 * 24 * HOUR;
const PAST_DELETION_LIMIT: u16 = 46 * 24;
const SCOPE: &str = "profile";
const JOINER: &str = "late joiner";
const MOST_SNAPSHOTS: usize = 2;
const MOST_STATES: usize = 1_000_000;

type FileId = u16;
type PeerId = usize;
type Label = (&'static str, &'static str);
type Done = (PeerId, Option<FileId>);

#[derive(PartialEq, PartialOrd)]
enum Listings {
    Whole,
    Partial,
    WithRemoved,
}

struct Bounds {
    devices: &'static [&'static str],
    writes: &'static [(&'static str, Option<&'static str>)],
    crashes: u8,
    listings: Listings,
    deletions_expire: bool,
}

struct File {
    payload: String,
    at: Millis,
    write: Option<(String, SyncRecord)>,
    snapshot: Option<SnapshotFile>,
}

impl File {
    fn new(payload: &str) -> Rc<File> {
        let (at, write, snapshot) = match parse_sync_file(payload).unwrap() {
            SyncFile::Snapshot(file) => (file.at, None, Some(file)),
            SyncFile::Log(mut log) => {
                let Op { k, h, v } = log.ops.pop().unwrap();
                assert!(log.ops.is_empty());
                let o = (log.device, log.seq);
                (log.at, Some((k, SyncRecord { h, v, o })), None)
            }
        };
        let payload = payload.to_owned();
        Rc::new(File {
            payload,
            at,
            write,
            snapshot,
        })
    }
}

#[derive(Default)]
struct Folder {
    files: RefCell<IndexMap<(String, usize), Rc<File>>>,
    copy: Cell<usize>,
    listed: RefCell<Vec<FileId>>,
    wrote: Cell<Option<FileId>>,
    removed: RefCell<Vec<FileId>>,
}

impl Folder {
    fn get(&self, id: FileId) -> Rc<File> {
        Rc::clone(&self.files.borrow()[usize::from(id)])
    }
}

fn name(id: FileId) -> String {
    format!("{id:05}")
}

impl Transport for Folder {
    fn write(&self, _: &str, payload: &str) -> Result<String, TransportError> {
        let mut files = self.files.borrow_mut();
        let entry = files.entry((payload.to_owned(), self.copy.get()));
        let id = FileId::try_from(entry.index()).unwrap();
        entry.or_insert_with(|| File::new(payload));
        self.wrote.set(Some(id));
        Ok(name(id))
    }

    fn read(&self, _: &str, known: &[String]) -> Result<Listing, TransportError> {
        let listed = self.listed.borrow();
        let files = listed.iter().map(|id| (name(*id), self.get(*id)));
        Ok(Listing {
            files: files
                .filter(|(id, _)| !known.contains(id))
                .map(|(id, file)| (id, file.payload.clone()))
                .collect(),
            present: listed.iter().map(|id| name(*id)).collect(),
            ..Default::default()
        })
    }

    fn remove(&self, _: &str, ids: &[String]) -> Result<(), TransportError> {
        let ids = ids.iter().map(|id| id.parse::<FileId>().unwrap());
        self.removed.borrow_mut().extend(ids);
        Ok(())
    }
}

#[derive(Clone, Default, Serialize)]
struct Peer {
    device: &'static str,
    state: ScopeState,
    clock: String,
    removing: Vec<FileId>,
    before: Option<PeerId>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Step {
    Write(usize),
    Read(Vec<FileId>),
    Snapshot(usize),
    CleanUp,
    RemoveOne,
}

#[derive(Clone, Default, PartialEq, Eq, Hash)]
struct World {
    peers: Vec<PeerId>,
    live: Vec<FileId>,
    gone: Vec<FileId>,
    time: u16,
    crashes: u8,
}

impl World {
    fn with(&self, i: usize, (peer, wrote): Done) -> World {
        let mut next = self.clone();
        next.peers[i] = peer;
        if let Some(id) = wrote {
            add(&mut next.live, id);
        }
        next
    }
}

fn add(ids: &mut Vec<FileId>, id: FileId) {
    if let Err(at) = ids.binary_search(&id) {
        ids.insert(at, id);
    }
}

fn at(time: u16) -> Millis {
    NOW + Millis::from(time) * HOUR
}

fn forgettable(record: &SyncRecord, now: Millis) -> bool {
    record.v.is_null() && now - hlc_wall(&record.h) > DELETION_LIMIT
}

fn writes(files: &[Rc<File>]) -> impl Iterator<Item = &(String, SyncRecord)> {
    files.iter().filter_map(|file| file.write.as_ref())
}

fn applied(state: &ScopeState, files: &[Rc<File>]) -> bool {
    writes(files).all(|(_, record)| is_applied(state, (&record.o.0, record.o.1)))
}

fn check_reader(peer: &Peer, files: &[Rc<File>], now: Millis) -> Result<(), String> {
    for (key, _) in writes(files) {
        let newest = writes(files)
            .filter(|(k, _)| k == key)
            .max_by(|(_, a), (_, b)| a.h.cmp(&b.h));
        let (_, newest) = newest.unwrap();
        let held = peer.state.records.get(key);
        if !held.map_or(forgettable(newest, now), |held| held == newest) {
            return Err(format!("it holds {held:?} instead of {newest:?}"));
        }
    }
    if !applied(&peer.state, files) {
        return Err("it doesn't know that it has every write".to_owned());
    }
    Ok(())
}

fn check_folder(live: &[Rc<File>], all: &[Rc<File>]) -> Result<(), String> {
    let forgotten = |key: &String, record: &SyncRecord, now: Millis| {
        writes(all).any(|(k, later)| k == key && later.h >= record.h && forgettable(later, now))
    };
    for write in writes(all) {
        let (key, record) = write;
        let held = live.iter().any(|file| match &file.snapshot {
            None => file.write.as_ref() == Some(write),
            Some(snapshot) => {
                covered(&snapshot.vv, (&record.o.0, record.o.1))
                    && snapshot.records.get(key).map_or_else(
                        || forgotten(key, record, snapshot.at),
                        |held| held.h >= record.h,
                    )
            }
        });
        if !held {
            return Err(format!("no file left holds {write:?}"));
        }
    }
    Ok(())
}

struct Walk {
    bounds: Bounds,
    folder: Folder,
    peers: IndexMap<String, Rc<Peer>>,
    done: HashMap<(PeerId, u16, Step), Done>,
    reached: BTreeMap<&'static str, usize>,
    label: Label,
}

impl Walk {
    fn intern(&mut self, peer: Peer) -> PeerId {
        let entry = self.peers.entry(serde_json::to_string(&peer).unwrap());
        let id = entry.index();
        entry.or_insert_with(|| Rc::new(peer));
        id
    }

    fn joining(&mut self, device: &'static str) -> PeerId {
        self.intern(Peer {
            device,
            ..Default::default()
        })
    }

    fn reach(&mut self, what: &'static str, reached: bool) {
        *self.reached.entry(what).or_default() += usize::from(reached);
    }

    fn take(&mut self, id: PeerId, time: u16, step: Step) -> Result<Done, String> {
        let key = (id, time, step);
        if let Some(done) = self.done.get(&key) {
            return Ok(*done);
        }
        let now = at(time);
        let mut peer = Peer::clone(&self.peers[id]);
        let (device, state) = (peer.device, &mut peer.state);
        let mut clock = Clock::with_clock(device, Some(&peer.clock), Arc::new(move || now));
        let mut options = ScopeOptions::default();
        self.folder.wrote.set(None);
        self.folder.copy.set(0);
        match &key.2 {
            Step::Write(n) => {
                let (k, value) = self.bounds.writes[*n];
                let (h, v) = (clock.tick(), value.map_or(Value::Null, Value::from));
                let o = (device.to_owned(), state.seq + 1);
                state.outbox.push(Op {
                    k: k.to_owned(),
                    h: h.clone(),
                    v: v.clone(),
                });
                state.put_record(k, SyncRecord { h, v, o });
                flush(state, &self.folder, SCOPE, device, &|| now, &mut options).unwrap();
            }
            Step::Read(listed) => {
                self.folder.listed.replace(listed.clone());
                let known = state.records.clone();
                pull(state, &self.folder, SCOPE, &mut clock, now, &options).unwrap();
                for (key, old) in &known {
                    let kept = state.records.get(key);
                    if !kept.map_or(forgettable(old, now), |new| new.h >= old.h) {
                        return Err(format!("it went back from {old:?} to {kept:?}"));
                    }
                }
            }
            Step::Snapshot(_) | Step::CleanUp => {
                if let Step::Snapshot(copy) = key.2 {
                    self.folder.copy.set(copy);
                }
                let force = key.2 != Step::CleanUp;
                let wrote = compact(state, &self.folder, SCOPE, device, now, &mut options, force);
                assert_eq!(wrote, Ok(force));
                peer.removing = self.folder.removed.take();
                let mut ages = peer.removing.iter().map(|id| now - self.folder.get(*id).at);
                if ages.any(|age| age < options.prune_grace) {
                    return Err("it removes a file within the grace period".to_owned());
                }
            }
            Step::RemoveOne => {
                peer.removing.remove(0);
            }
        }
        peer.state.files.sort_keys();
        peer.state.records.sort_keys();
        peer.clock = clock.last();
        peer.before = (!peer.removing.is_empty()).then(|| peer.before.unwrap_or(id));
        let done = (self.intern(peer), self.folder.wrote.get());
        self.done.insert(key, done);
        Ok(done)
    }

    fn files(&self, ids: &[FileId]) -> Vec<Rc<File>> {
        ids.iter().map(|id| self.folder.get(*id)).collect()
    }

    fn next(&mut self, world: &World) -> Result<Vec<(Label, World)>, String> {
        let mut out = Vec::new();
        let (time, now) = (world.time, at(world.time));
        let gone = self.files(&world.gone);
        let files = [self.files(&world.live), gone.clone()].concat();
        let written = writes(&files).count();
        let snapshots = files.len() - written;
        let may_crash = world.crashes < self.bounds.crashes;
        let crashed = |i, done| {
            let mut next = world.with(i, done);
            next.crashes += 1;
            next
        };

        self.label = (JOINER, "reads what is left");
        let joiner = self.joining(JOINER);
        let joined = self.take(joiner, time, Step::Read(world.live.clone()))?;
        check_reader(&self.peers[joined.0], &files, now)?;

        let (mut cleaning, mut all_read) = (0, true);
        for (i, &id) in world.peers.iter().enumerate() {
            let peer = Rc::clone(&self.peers[id]);
            let device = peer.device;
            all_read &= applied(&peer.state, &files);
            if let Some(file) = peer.removing.first() {
                cleaning += 1;
                self.label = (device, "removes a file");
                let mut next = world.with(i, self.take(id, time, Step::RemoveOne)?);
                if let Ok(at) = next.live.binary_search(file) {
                    next.live.remove(at);
                    add(&mut next.gone, *file);
                    check_folder(&self.files(&next.live), &files)?;
                    self.reach("log removed", files[at].snapshot.is_none());
                    self.reach("snapshot removed", files[at].snapshot.is_some());
                }
                out.push((self.label, next));
                if may_crash {
                    self.reach("crash while removing", true);
                    let next = crashed(i, (peer.before.unwrap(), None));
                    out.push(((device, "crashes while removing"), next));
                }
                continue;
            }

            self.label = (device, "reads the whole folder");
            let done = self.take(id, time, Step::Read(world.live.clone()))?;
            check_reader(&self.peers[done.0], &files, now)?;
            self.reach("stale reader returns", !applied(&peer.state, &gone));
            out.push((self.label, world.with(i, done)));

            let known = peer.state.files.keys().map(|id| id.parse().unwrap());
            let known: Vec<FileId> = known.collect();
            let old = |least| {
                if self.bounds.listings >= least {
                    usize::MAX
                } else {
                    0
                }
            };
            let live = world.live.iter().take(old(Listings::Partial));
            let removed = world.gone.iter().take(old(Listings::WithRemoved));
            for file in live.chain(removed).filter(|file| !known.contains(file)) {
                self.label = (device, "reads one more file from an old listing");
                let mut listed = known.clone();
                add(&mut listed, *file);
                let done = self.take(id, time, Step::Read(listed))?;
                self.reach("removed file still listed", world.gone.contains(file));
                out.push((self.label, world.with(i, done)));
            }

            if let Some((key, value)) = self.bounds.writes.get(written) {
                self.label = (device, "writes");
                let deleted = peer.state.records.get(*key).is_some_and(|r| r.v.is_null());
                self.reach("re-add over a deletion", deleted && value.is_some());
                let done = self.take(id, time, Step::Write(written))?;
                out.push((self.label, world.with(i, done)));
            }

            if snapshots < MOST_SNAPSHOTS && !peer.state.vv.is_empty() {
                self.label = (device, "writes a snapshot");
                let done = self.take(id, time, Step::Snapshot(snapshots))?;
                let kept = self.peers[done.0].state.records.len();
                self.reach("deletion forgotten", kept < peer.state.records.len());
                out.push((self.label, world.with(i, done)));
                if may_crash {
                    let next = crashed(i, (id, done.1));
                    out.push(((device, "writes a snapshot and crashes"), next));
                }
            }

            self.label = (device, "cleans up without a snapshot");
            let done = self.take(id, time, Step::CleanUp)?;
            let removes = !self.peers[done.0].removing.is_empty();
            self.reach("clean-up without a snapshot", removes);
            out.push((self.label, world.with(i, done)));
        }
        self.reach("two devices remove at once", cleaning > 1);
        let mut later = |label, hours| {
            let mut next = world.clone();
            next.time += hours;
            out.push((("time", label), next));
        };
        if time % PAST_DELETION_LIMIT == 0 {
            later("passes the grace period", 1);
        }
        let expired = time >= PAST_DELETION_LIMIT;
        if self.bounds.deletions_expire && !expired && all_read && written > 1 {
            later("passes 46 days", PAST_DELETION_LIMIT);
        }
        Ok(out)
    }

    fn describe(&self, world: &World) -> String {
        let files = self.files(&world.live).into_iter();
        let names = files.map(|file| match (&file.write, &file.snapshot) {
            (Some((key, r)), _) => format!("log {}{} {key}={}", r.o.0, r.o.1, r.v),
            (_, snapshot) => format!(
                "snapshot {:?}",
                snapshot.as_ref().map(|s| (&s.device, &s.vv))
            ),
        });
        names.collect::<Vec<_>>().join(", ")
    }
}

fn walk(bounds: Bounds, must_reach: &[&str]) {
    let start = std::time::Instant::now();
    let mut walk = Walk {
        bounds,
        folder: Folder::default(),
        peers: IndexMap::new(),
        done: HashMap::new(),
        reached: BTreeMap::new(),
        label: ("", ""),
    };
    let devices = walk.bounds.devices.iter();
    let first = World {
        peers: devices.map(|device| walk.joining(device)).collect(),
        ..Default::default()
    };
    let mut worlds = IndexMap::from([(first, (0, ("", "")))]);
    let (mut at, mut steps) = (0, 0);
    while let Some((world, _)) = worlds.get_index(at) {
        let world = world.clone();
        let next = walk.next(&world).unwrap_or_else(|broken| {
            let mut trail = vec![format!("{} {}: {broken}", walk.label.0, walk.label.1)];
            while at > 0 {
                let (world, (parent, label)) = worlds.get_index(at).unwrap();
                trail.push(format!(
                    "{} {} -> [{}]",
                    label.0,
                    label.1,
                    walk.describe(world)
                ));
                at = *parent;
            }
            trail.reverse();
            panic!("a published write was lost:\n{}", trail.join("\n"));
        });
        steps += next.len();
        for (label, world) in next {
            worlds.entry(world).or_insert((at, label));
        }
        assert!(worlds.len() <= MOST_STATES, "too many states");
        at += 1;
    }
    let (states, calls) = (worlds.len(), walk.done.len());
    let took = start.elapsed();
    eprintln!("complete: {states} states, {steps} steps, {calls} calls, {took:?}");
    eprintln!("reached: {:?}", walk.reached);
    for what in must_reach {
        assert!(walk.reached[what] > 0, "never reached: {what}");
    }
}

#[test]
fn two_keys_survive_old_listings_and_a_crash() {
    walk(
        Bounds {
            devices: &["A", "B"],
            writes: &[("k", Some("one")), ("j", Some("one"))],
            crashes: 1,
            listings: Listings::WithRemoved,
            deletions_expire: false,
        },
        &[
            "clean-up without a snapshot",
            "crash while removing",
            "log removed",
            "removed file still listed",
            "snapshot removed",
            "stale reader returns",
            "two devices remove at once",
        ],
    );
}

#[test]
fn a_deletion_holds_through_a_crash_and_past_its_age_limit() {
    walk(
        Bounds {
            devices: &["A", "B"],
            writes: &[("k", Some("one")), ("k", None)],
            crashes: 1,
            listings: Listings::Partial,
            deletions_expire: true,
        },
        &["crash while removing", "deletion forgotten"],
    );
}

#[test]
fn a_key_added_again_after_its_deletion_survives() {
    walk(
        Bounds {
            devices: &["A", "B"],
            writes: &[("k", Some("one")), ("k", None), ("k", Some("two"))],
            crashes: 0,
            listings: Listings::Whole,
            deletions_expire: false,
        },
        &["re-add over a deletion", "snapshot removed"],
    );
}

#[test]
fn three_devices_keep_a_deletion() {
    walk(
        Bounds {
            devices: &["A", "B", "C"],
            writes: &[("k", Some("one")), ("k", None)],
            crashes: 0,
            listings: Listings::Whole,
            deletions_expire: false,
        },
        &["stale reader returns", "two devices remove at once"],
    );
}
