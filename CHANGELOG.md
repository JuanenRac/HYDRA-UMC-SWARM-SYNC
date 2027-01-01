# Changelog

All notable changes to this project are documented here.

## [Unreleased]

### Fixed

- A request that announced an enormous body could end the process: the HTTP library now throws an unread body away through a small fixed buffer (a patched copy in `vendor/tiny_http`).
- A few request bodies that never arrived held every worker thread: requests are served by a larger pool, a body has a deadline, and `GET /health` never waits for the pool.
- A journal line cut by a power loss, or by a write that failed, no longer stops the node from starting or spoils the next line.
- Replication no longer stops for good when one entry is invalid or collides: that entry is set aside and counted, and the rest of the exchange goes on.
- The state is exchanged in pages, so a state larger than the body limit still replicates.
- A deletion made through `/reconcile` is no longer undone by an older value of a peer.
- `/reconcile` applies the typed checks of `/merge`, refuses a zone reservation that another holder has live and a robot state older than the stored one (`409`), and limits the number of cells and writes.
- Tombstones do not expire early when the wall clock jumps.
- With only the key of the SERVER configured the Host check stays on and `POST /merge` from an anonymous caller is refused.
- `serve` ends with status 2 on an unknown or incomplete option.

### Added

- `--bootstrap` to take over the state of the peers when a node starts empty, and `--robot-state-stale-ms`.
- `GET /state?ages=1`, paging of `GET /state?full=1`, and the health of the replication in `/health` and `/stats`.

### Changed

- The README files in the eight languages state the current number of automated tests, 270.

### Added

- A screenshot in the README, in the eight languages, from a real run with made-up sample data.

- READMEs: the safety note says which real machines motion commands have moved (a 3D printer and a pick and place machine, not a CNC or a laser).

## [0.2.4] - Peer exchange and typed value edge tests

### Added

- **Tests of the reasons a signed token is refused:** one test gives the exact reason for each defect of the token of the SERVER (malformed parts, a character outside the alphabet, a header or a body that is not an object, the algorithm, the signature, an expiry that is absent, null or already reached, text in the not-before and issued-at claims, the edges that are accepted, no user and no role).

### Changed

- The lock of the shared tools records the current text of `tools/status_lights.py` and `tools/universal_readme_check.py`.
- The name and e-mail of the author are now in the file headers.

- **The shared project tool is refreshed:** `doctor` counts a CHANGELOG note written right under the version heading, and the ecosystem release check reports a clear problem when `repositories` is not a list.
- **The README is regenerated from its source:** the iOS app is listed as SwiftUI in the related repositories, in the eight languages.

- **Tests of the exchange with a peer and of the clock error, and a higher coverage floor:** `pull`, `push` and `time_probe` are tested against a canned peer on a loopback port (a good answer, an answer with another status, a body that cannot be read, an answer over the size cap, a peer that is not listening), and so is the message of the clock overflow error and a header line without a colon. The floor of the line coverage goes from 96 to 96.8.

- **Edge-case tests of the typed values and of the tombstone dating, 15 new tests:** the 64-byte limit of an id is tested in bytes (a two-byte character counts twice) and at 64 and 65, blank owners, empty ids, an attempt that is not a whole number (bool, null, text, a fraction, an exponent, negative, one over the largest `u64`) and the largest attempt without a wrapping generation, a record that is not an object, a final newline (accepted) and text after the JSON (refused), fields of the wrong JSON type, the order in which an unknown field is named, exact prefixes (case, missing slash), the 1e-6 tolerance of the pose quaternion on both sides (zero, negative and overflowing lengths included), `NaN`/`Infinity`/out-of-range numbers and the inclusive battery limits. For the tombstone dating: a window of zero, the largest window and age without wrap-around, the epoch as a deletion time, a time equal to now, an empty state, and `attach` leaving a tombstone of another stamp untouched. No code changes. Not run on hardware.

## [0.2.3] - Hardening and fixes

- **The shared tool lock no longer names the removed workflow:** `tools/shared_tools.lock.json` drops `dashboard-dispatch.yml`, which is not part of the repository any more.

- **No workflow runs on a timer any more:** the scheduled triggers (and the notice sent to the central dashboard, where there was one) are removed, so GitHub Actions only works on the software of this repository when it changes or when a person starts it.

- **A web page can no longer use this service through the browser of its own machine:** with no token configured, a page opened on the same computer could point its domain at 127.0.0.1 (DNS rebinding) and read from and post to the API. While the service listens on loopback with no token, a request whose `Host` or `Origin` header does not name this machine now gets `421`; `HYDRA_UMC_SWARM_SYNC_ALLOWED_HOSTS` lists other names to accept (comma separated). A service with a token is not affected.

## [0.2.2] - Key and token files saved with a byte order mark are read

- **Key and token files saved with a byte order mark are read:** a file written by an editor of Windows as "UTF-8 with BOM" kept the mark in front of the secret, so the tokens of the server were refused. The mark is dropped now; a file in another encoding (UTF-16) is refused.
- **A separate secret for the exchange between peers (`SWARM_SYNC_PEER_SECRET`, off by default):** when set, `POST /merge` and `GET /state?full=1` accept only that secret, so a node that holds just the shared secret can no longer pass as a peer and write as another node; this node's gossip presents it. Unset, nothing changes.
- **`--stats-require-secret` closes `GET /stats` behind the shared secret:** the route lists the address of every peer, its last error and its counters and was always open. With a secret set and the flag given (off by default, so nothing changes until it is passed) it answers `401` without `Authorization: Bearer <secret>`, like `/metrics`; a node with no secret warns that the flag has no effect. A test covers the three cases.

- **A short shared secret is reported at start, and `--strict-secret` refuses it:** a `SWARM_SYNC_SHARED_SECRET` of fewer than 24 characters prints a warning; with `--strict-secret` (off by default) the node does not start (`fatal`, exit 2). A test covers the length in characters.


## [0.2.1]

- **The SDK pin and the shared tools are up to date:** the SDK dependency names the newest release tag, and the shared tools are the canonical copies again.
- **A merge is applied to the state of the node itself instead of to a copy of it (`merge_report_in_place`, `merge_entries_in_place`):** the work of a merge is now proportional to the request and not to the whole state, the keys that changed come back with the result so that a later step can write down only those, and a refused merge (an identical stamp claiming two different values, a clock at the end of its range) leaves the state as it was because the collision is checked over the whole request before the first change. The copying forms stay and are built on the same code, and seeded random merges check that both give the same state, the same conflicts and the same next time. `POST /merge` and the gossip rounds use it now: the state is not copied for each request, with the journal on only the keys that changed are read and written (one line for one key, however large the state), and a merge that cannot be written down puts the keys of the request back as they were and answers `500`. Without a journal the whole state is still written, as before.

- **A journal of the changed entries instead of the whole state at every merge (`--journal-max-bytes N`, off by default; at least 4096):** with a state file and this option, a merge appends only the entries whose stamp or value changed to `<state file>.journal` (one line each, synced to disk before the answer) and writes a whole new snapshot, dropping the journal, only once the journal is longer than N bytes. Loading reads the snapshot and then replays the journal; a last line cut short by a crash is ignored, a damaged line in the middle stops the start like a damaged snapshot, and replaying a line the snapshot already holds changes nothing, so a crash between the snapshot and the removal of the journal is harmless. Any whole snapshot (for example after tombstones are dropped) removes the journal, so a purged tombstone does not come back. Without the option nothing changes. 7 new tests.
- **A simulation bench, 5 tests of the small commands and a coverage floor on CI:** the workflow `Simulation bench` runs `src/simulation_bench.rs`: five simulated cells with their own logical clocks write and delete at random while a simulated network drops, duplicates, delays and reorders the states they send, cuts the swarm into groups for two windows and crashes cells that come back empty (20 seeds without crashes, 20 with them); once the network heals every cell holds the same entries, the same state is the join of the cells in any order, hearing a state twice changes nothing, a delete beats the stale copy of a cell that was cut off, and a stamp reused for another value after a lost clock is refused by `merge_report` instead of being merged silently. The tests of `tests/cli_tools.rs` cover `writer-id`, `reseal` (every refusal and the success that leaves its input alone) and the refusals of `serve` for the clock configuration, the retention window and the identity key. The workflow `Coverage` measures the line coverage with `cargo llvm-cov` and fails under a floor.
- **A node can write only as the writer of its own credential (`--identity-key-file`, off by default):** the version stamp of an entry names the node that wrote it, and until now the client chose it, so anyone with the shared secret could write as another node. With the signing key of the server given, `POST /reconcile` needs a signed token of a user who may write (a viewer is refused, and the shared secret alone is not enough for this route) and every cell must name `writer_for(username)`, a number made from the user name; another writer answers `403` with the expected one and nothing is written. `POST /merge` and the gossip keep the shared secret. Two commands help the change: `writer-id USER` prints the number of a user, and `reseal --state-file F --out G --map OLD=USER` writes a copy of a state with the writer `OLD` of its entries replaced (the old file is never touched and an existing one is never overwritten). `node_writer.rs`, `server_identity.rs` and `hmac.rs` (the canonical copies of the family), five tests of the route and three of the migration.
- **Tests of the binary when it starts:** 5 new integration tests that start `serve` on a free port and read it over a real socket (health, stats as JSON, a route that does not exist, the shared secret asked for on the state while the health stays open, and the port closed once the node is stopped); no behaviour changes.
- **README: the platform statement:** a note says that where the README speaks of the CM5 it means the pilot bench that runs today, and that the target platform of HYDRA-UMC, an NVIDIA Jetson Orin NX 16 GB, is a design that has not been built or tested.
- **Old tombstones can be dropped after a retention window, off unless `--tombstone-retention-ms N` (at least 60000) asks for it.** A tombstone deleted more than N milliseconds ago is dropped by a check that runs about four times per window and is saved like any merge (`GET /stats` shows `sync.tombstonesPurged`). **Risk:** a node that was away longer than the window and still holds a live copy of a key deleted meanwhile brings it back to life when it reconnects; choose a window much longer than the longest outage you accept, and keep the clocks close because the age is wall-clock. **Exchange format:** with a window on, a tombstone is sent with an optional `deletedAtMs` (wall-clock ms of the delete) in `GET /state?full=1` and in pushes; live entries and nodes with the window off send no such field, a node that does not know the field ignores it, an entry that arrives without it is dated when first seen (it is only kept longer), a time in the future is taken as the arrival time and the earliest of two reported times is kept so nodes drop a tombstone together. The time lives beside the map (`src/retention.rs`), never in the stamp, so the order of entries and the merge laws are unchanged; the dates are kept in memory, so tombstones loaded from the state file are dated at the restart. `LwwMap` gains `tombstone_stamps` and `purge_tombstones` (a tombstone is dropped only if it is still the one that was looked at). New tests: 18 (the table of times, the optional field in both directions, the drop and its persistence, old and bare and future times through `POST /merge`, two nodes agreeing on a time, a node without a window merging one with a window, and the resurrection a purge allows, shown as a test).

- Build version synchronized with `hydra-umc.project.json` and the repository-native version source.

## [0.2.0] - The build test of the repository compiles only on CI or when allowed: for the stacks that compile (rust, go, android, flutter, firmware-c), tools/buildtest.py prints BUILDTEST=SKIPPED with exit status 2 on a plain PC, never a...

- **The build test of the repository compiles only on CI or when allowed:** for the stacks that compile (`rust`, `go`, `android`, `flutter`, `firmware-c`), `tools/build_test.py` prints `BUILD_TEST=SKIPPED` with exit status 2 on a plain PC, never a pass; `ALLOW_LOCAL_BUILD=1` allows it and a CI runner always may. The `python` and `node` stacks are not locked.

## [0.1.9] - The metrics route is off by default and opens only from the configuration file, loopback only, and the clock sync by software stays off by default

- **`GET /metrics` is off by default and loopback-only:** the `metrics` section of the configuration file (`{"metrics": {"enabled": true}}`, in the file given with `--clock-sync-config`) opens it. Closed, the route answers `404`; open, it answers a caller on this machine, or any caller with the shared secret when the node has one.

- **`GET /metrics` in the text format of Prometheus:** the version, the uptime, the responses by class of status (2xx to 5xx) and the health, the aggregate of the checks of the service (the state and the sync evidence are readable); only numbers about the service, never a key, a value, a cell, an address or a secret. Behind the shared secret when the node has one (`401` without it). The code is the canonical `service_metrics.rs` of HYDRA-UMC-SDK, copied byte for byte.
- **Clock sync by software, off by default:** with a file given to `--clock-sync-config` whose `clock_sync` section is enabled, `GET /time` answers and each peer is probed every few seconds with the NTP offset and round-trip formulas; `GET /stats` shows per peer the offset of the probe with the smallest round trip of the window, the round trip (minimum, average, maximum), the jitter and the probes accepted and rejected, in microseconds. It is the step before PTP, without hardware timestamps. 12 new tests.

## [0.1.8] - Steadier gossip test

- **Steadier gossip test:** the test of a peer that is down or wrong keeps its port taken by a listener that hangs up instead of releasing it (a released port can be given to another node of the same run), and the wait for an effect has a limit that a loaded machine cannot reach.

## [0.1.7] - Missions and zone reservations as typed values with a fencing token

- **Missions and zone reservations are typed values with a fencing token.** What is written under `mission/<id>` (status, owner, attempt) or `zone_reservation/<id>` (holder, attempt, expiry) has to be a valid record, and its generation has to be `attempt + 1`: the generation is compared before the time, so the record of a newer attempt wins on every node whatever the clocks say and a node that was cut off cannot overwrite a takeover with its old attempt. `POST /reconcile` takes an optional `generation` on a write for this; a record with the wrong generation, an unknown field or a status outside the lifecycle is a `422`. Tried with two in-memory nodes joined by a link that can be cut, and over HTTP on one node.

## [0.1.6] - An add-wins presence option, the state of a robot as a typed value, a conflicts route and the universal README

- **`--presence add-wins`:** an option for how a delete and a concurrent add of the same key are resolved. By default (`delete-wins`) nothing changes: a delete beats every add of the same life. With `add-wins` an add that is later than the delete, and so did not see it, survives, while an add of an earlier life or an earlier time still loses. The order stays total, so the merge laws hold; every node of a swarm must use the same value. Tried with unit tests of the merge laws, never across a real partition.
- **The state of a robot is a typed value.** What is written under the key `robot_state/<robot_id>` (by `POST /reconcile` or received by `POST /merge`) has to be a `RobotState` of the SDK: JSON that passes the vendored schema, with the `robot_id` of the key and a pose quaternion of unit length; otherwise the request is a `422` and nothing is merged. Deletions and every other key are unchanged. The missions stay a pending item of the swarm contract.
- **`GET /conflicts`:** the history of the conflicts a node resolved (key, winning writer, losing writer and time), newest first, up to the most recent 200 and with `?limit=N`; `/stats` kept only the last one. It needs the shared secret when one is set, like `/state`.
- **README in the universal layout:** the README and its seven translations follow the layout that the four families share (22 sections in a fixed order), with an architecture picture and a repository-structure picture drawn from `docs/architecture.json` and `docs/structure.json`; the CI validator checks both pictures and the file tree.

- **The layout of the README is checked in the CI:** the validator runs `tools/universal_readme_check.py` and lists, as a warning, what differs from the universal layout of the README.

## [0.1.5] - The licence declared in the package metadata is GPL-3.0-or-later,

- **Two nodes can now exchange their full state, and a node can follow its peers.** `GET /state?full=1` answers every entry with its time, writer and generation, tombstones included; `POST /merge` merges entries of that shape after checking them (size, a time within `--max-time-jump`, a generation within the new `--max-generation-jump` of the key's own, no generation 0); a `Write` of a scenario may carry `deleted: true`. `--peer URL` (repeatable), `--gossip-interval-ms` (at least 1000) and `--gossip-push` make the node ask its peers for their state, and optionally send its own, with the shared secret as bearer token; `GET /stats` reports each peer and the number of merges. A reported conflict now carries both generations, and the code documents that the generation is compared before the time. Tried between nodes on one machine, never across a real partition.
- The manifest declares the health path of the service (`service.health_path: /health`), so the ecosystem status and the service registry of the SDK can probe it over HTTP and not only by its port.
- Building no longer changes the version; raising it is the explicit `bump` command (`python tools/hydra_project_tool.py bump`). The build scripts only report the version they built, and CI fails if a build script runs a bump.
- The banner follows the animated style of the ecosystem banners, with the name, the kind and the technologies of the project.
- **The licence declared in the package metadata is GPL-3.0-or-later,** like the headers of the code and the rest of the ecosystem (it said GPL-3.0-only).
- Added `tools/hydra_project_tool.py`: the same `validate`, `test`, `version`, `status` and `bump` commands in every repository. The checks run with `HYDRA_UMC_CI=1` and fail if the version changes; only `bump` changes it.

## [0.1.4]

- Maturity is functional: nothing here has been verified on real hardware yet.
- The READMEs say, in the eight languages, what is planned and what has only been tested against fakes, emulators or fixtures, and carry a short safety and security status note.

## [0.1.3] - A write cannot capture a key for good, and a node that cannot start says so

- **A write too far ahead is refused (`422`).** The Lamport `time` and the `writer` of a write are whatever the caller sends. A write with a time near `u64::MAX` won every conflict for ever and, because the clock refuses to pass it, could never be overwritten or followed by an honest write: the key stayed captured until somebody edited the state file by hand. Each request may now move a time at most `--max-time-jump` (default 1000000) past the newest time already in the state, so whatever one request writes the next can correct. A client that stamps writes with wall-clock milliseconds must raise the flag.
- **A state file that cannot be read stops the start with status 2.** The state is read before the port is bound. Before, the process printed that it was listening, then logged the failure and exited with status 0, so systemd did not restart it and compose restarted it in a loop with no error signal.
- **Four workers serve requests,** and a body that announces more than 1 MiB is refused before it is read: a slow upload holds one worker, not the node.
- **Errors say what went wrong:** `409` when the node's own clock cannot advance, `422` for a refused write, `400` for a collision inside the request.
- **The merge no longer runs twice per request,** and the `converged` field is gone from the response and the CLI output: both orders computed the maximum per key of the same entries, so it was always `true` and the failure branch could never run. That merging in any order gives the same state is pinned by the property tests of the CRDT.
- `GET /health` answers without a token. The state file's directory is created when missing (before, every reconcile answered 500 after doing the work). `bump_version.py` keeps `Cargo.lock` at the new version, so a locked build no longer fails.
- Documentation: the package description, the README (the PTP clock and the sub-100 ns badge were presented as what the service does; they are the roadmap), the diagram, the manifest technologies and `docs/CLI_REFERENCE.md` (versions, paths, error text) now say what exists; the optional secret is described as a shared secret, not mutual authentication. 70 tests.

## [0.1.2] - Refuses to be an open node on the network; bounded bodies; durable state

- **Network address needs the secret:** `serve` on an `--addr` that is not loopback refuses to start (`fatal`, exit 2) unless `SWARM_SYNC_SHARED_SECRET` is set; `--allow-anonymous` runs an open node on purpose for a lab. A node that merges what any machine sends it let that machine rewrite the swarm view of itself. The loopback check accepts a host with or without a port.
- **Bounded request bodies:** a `POST /reconcile` body over 1 MiB is refused with `413` before it is read; it used to be read into memory without a limit.
- **Durable state file:** the state is written to a temp file, forced to disk and renamed over the real file (and the directory synced), so a power cut cannot leave a truncated or empty state.
- Three new tests (62 in all): the loopback check in both forms, the start-up refusal rules, and the 413.

## [0.1.1] - Sync evidence in /stats

- `GET /stats` now includes a `sync` block: how many reconciliations completed, how many
  conflicts they resolved, which key and which writer won the most recent conflict, and how
  many milliseconds ago the last reconciliation finished (null before the first one). The
  fields that were already there are unchanged. One new test.

## [0.1.0] - Real opt-in mutual authentication for /reconcile and /state

- Before this, any caller on the same network as a node could `POST
  /reconcile` fabricated cell state into it, or read its full state via
  `GET /state`, with no way at all to tell who was calling. `SWARM_SYNC_SHARED_SECRET`
  (env var only, no CLI flag) now gates both routes behind a real,
  constant-time-compared `Authorization: Bearer <token>` check when set.
  Unset, behavior is unchanged - the same LAN-trust posture this project
  has documented from the start. `GET /stats` stays open either way. 7
  new tests (58 total, up from 51).

## [0.0.9] - Real tombstone (delete) support with generation-guarded conflict resolution

`LwwMap` gains a real, first-class delete instead of merely absent-vs-
present-in-`entries`:

- **`Entry.value` is now `Option<V>`** - `None` is a real tombstone, not
  "this key never existed". `get`/`len`/`is_empty`/`keys`/`snapshot`
  all stay tombstone-invisible, matching their pre-existing contract.
- **`LwwMap::remove(key, time, writer)`** - the real counterpart to
  `set`, obeying the exact same conflict rule (a losing stamp is
  ignored).
- **`Stamp` grows a `generation: u64` field**, declared first so it
  stays the PRIMARY sort key. `generation` increments only on a real
  create/delete life-phase TRANSITION for a key, never on an ordinary
  same-phase update - this is what actually stops a stale peer's add
  from resurrecting a real delete after a merge, something raw Lamport
  time alone cannot do: a peer that deleted-then-recreated a key twice
  (generation 3) now always beats a peer still holding a stale add from
  generation 1, even when that stale add's own raw time is numerically
  higher purely from clock drift on unrelated keys while partitioned.
  `merge()`'s own commutative/associative/idempotent join-semilattice
  laws needed no logic changes at all - prepending a field to an
  already-totally-ordered `Stamp` tuple keeps it a total order.
- **`entries_with_stamps()`/`restore_entry()`** - the real save/reload
  contract `store.rs` needs to survive a process restart without losing
  a tombstone or resetting a generation (a fresh stamp on reload would
  let a stale write the pre-restart map had already correctly beaten
  wrongly win afterward). `store.rs`'s own `PersistedEntry` now carries
  `value: Option<String>` and `generation`, and `load()` uses
  `restore_entry` instead of `set` to replay history faithfully rather
  than recording a fresh write.
- 12 new `LwwMap` unit tests (tombstone visibility, generation-guarded
  merge in both directions, the documented ordering assumption behind
  `next_generation`, `restore_entry`'s exact-stamp trust) and 3 new
  `store.rs` tests (a real deletion survives save/load as a tombstone,
  and still beats a stale remote add after a real restart). 51/51 tests
  pass, `cargo fmt --check` + `clippy -D warnings` clean.
- **Known, deliberate gap:** `remove()` is not yet reachable from a real
  request - `reconcile.rs`'s own `Cell`/`Write` contract has no way to
  express "this write is a delete" yet. Wiring a real delete into the
  actual `/reconcile` request contract is separate, larger scope left
  for later, not invented here without a real reference for its shape.

## [0.0.8] - A same-stamp collision inside one cell no longer disappears silently

- `build_cell_map()` used plain `LwwMap::set` to build one cell's own
  local map from its `writes` list - two writes for the SAME key at the
  identical (time, writer) stamp but DIFFERENT values (the real
  "impossible conflict" already refused elsewhere when it happens ACROSS
  two cells) silently kept whichever was listed first and discarded the
  other with no trace, entirely before the cross-cell merge this
  project's own `reconcile_with_prior()` performs ever got a chance to
  see it - permuting that cell's own write order could then silently
  change which value "won", with neither permutation ever reported as a
  conflict.
- Add `LwwMap::set_checked`, the same identity-collision check
  `merge_report` already does for a cross-map merge, now available for
  building a single map from a sequence of writes too. `build_cell_map`
  uses it and now returns a real, refusable error instead of a plain map.
- Add real regression coverage confirmed to fail without the fix and
  pass with it: 2 `LwwMap` unit tests (`set_checked` directly, including
  a side-by-side proof of what plain `set` gets wrong) and 3 end-to-end
  `/reconcile` tests, including permuting the two colliding writes and
  confirming a true idempotent duplicate still merges cleanly.

## [0.0.7] - Rejects an "impossible" merge conflict instead of silently diverging

A real gap:

- **`LwwMap::merge_report`** now detects the one case the CRDT's own
  single-writer invariant should make impossible: two entries carrying
  the IDENTICAL `(time, writer)` stamp but DIFFERENT values (a corrupted
  message, a writer bug reusing a logical time, or a malicious peer).
  There is no principled stamp-based way to pick a winner when the stamps
  are equal, so instead of silently keeping one side's value (which used
  to make plain `merge()` order-dependent for exactly this case -
  `a.merge(&b)` and `b.merge(&a)` could disagree, quietly breaking the
  commutativity this CRDT is supposed to guarantee), `merge_report` now
  returns a real `IdentityCollision` error naming the key, stamp, and
  both competing values. `reconcile_with_prior` (the real path both the
  CLI and `POST /reconcile` use) propagates this as
  `ReconcileError::ImpossibleConflict`, refusing to produce a `converged`
  verdict at all rather than papering over an anomaly its own merge
  couldn't resolve. A true identical duplicate (same stamp, same value -
  e.g. a retried gossip round) is still correctly treated as a no-op,
  not a rejection.
- **`LamportClock::tick`/`observe`** used plain `+= 1`, which panics in a
  debug build and silently wraps to 0 in a release build once the
  counter reaches `u64::MAX` - a wrap would suddenly make the clock look
  older than every event it had ever seen, letting already-superseded
  writes win again. Both now use `checked_add` and return a new
  `ClockOverflowError` instead, so causal order is frozen rather than
  reset if this astronomically unlikely edge is ever actually hit.
- 6 new tests (2 in `crdt.rs`, 2 in `lamport.rs`, matching a corrected/
  extended assertion in a 3rd) covering the rejection, the still-correct
  idempotent-duplicate case, and both clock functions refusing to wrap.

`LwwMap::merge_report`'s signature is a breaking change (now returns
`Result<..., IdentityCollision<K, V>>`); so is `LamportClock::tick`/
`observe` (now `Result<LamportTime, ClockOverflowError>`). Plain
`merge()` is unchanged - see its own updated header comment for exactly
which callers need `merge_report` instead.

## [0.0.6] - Real per-node persistence: /reconcile now remembers

- `POST
  /reconcile` was fully stateless - every call merged only the scenario
  in that one request body and discarded the result, so a real running
  server never remembered a previous call, and a restart never lost
  anything because there was never anything to lose.
- **`src/store.rs`** (new) - real, opt-in per-node persistence: `load`/
  `save` a real JSON file holding this node's own current
  `LwwMap<String, String>` (key, value, AND its real conflict-resolution
  stamp - `crdt.rs`'s new `entries_with_stamps()` - so a reload
  re-establishes the exact same convergence state, not a fresh one that
  could let a straggler write wrongly win a conflict it had already
  lost). Real crash-safe atomic write (temp file + rename), same pattern
  this ecosystem already uses everywhere durability matters.
- **`src/reconcile.rs`** - new `reconcile_with_prior(scenario, prior)`:
  merges the incoming scenario's own cells AND a node's own prior state
  into the exact same real forward/backward convergence check
  `reconcile()` already performs - `prior` merges in exactly like one
  more real cell, no special case. The original `reconcile()` is now a
  thin wrapper (`reconcile_with_prior(scenario, LwwMap::new())`) -
  completely unchanged behavior for the CLI and every existing test.
- **`src/server.rs`** - `run()` now takes an `Option<PathBuf>`: unset,
  exactly the original memory-only behavior for the process's lifetime;
  set, this node's own state is loaded at startup and every successful
  `/reconcile` persists the new merged result back to disk - a real save
  failure is a real `500`, not a silent "it worked" that quietly didn't.
  New `GET /state` (this node's own current merged state, plain
  key/value); `GET /stats` gained a real `persistent` field.
- **`src/main.rs`** - new `serve --state-file PATH` flag (or
  `SWARM_SYNC_STATE_FILE`).
- Verified for real, end to end: built the release binary, ran it
  against a real state file, `POST /reconcile`'d a real scenario, killed
  the process, and started a genuinely new one pointed at the same file
  - `GET /state` reported the exact same accumulated state, and a
  further `/reconcile` against the new process correctly merged onto it.
- `cargo fmt --check`/`cargo clippy --all-targets -- -D warnings`/`cargo
  test --all-targets` all pass (30 tests, stable across 3 consecutive
  runs - this project's tests spawn real threads/real TCP connections).
- `systemd/hydra-umc-swarm-sync.service` and
  `HYDRA-UMC-OS/provisioning/install_swarm_sync.sh` updated to wire
  `--state-file` at a real, durable, `ProtectSystem=strict`-writable
  path (separate repo, separate commit).

## [0.0.5]

- **Fixed CI**: `cargo fmt --check` was failing on `src/reconcile.rs`/
  `src/server.rs` (lines never reflowed to the 100-column limit), and
  `cargo clippy -- -D warnings` was failing on an unused top-level
  `use std::io::Read` (only actually needed inside `mod tests`, moved
  there) and `std::io::Error::new(ErrorKind::Other, e)` (now
  `std::io::Error::other`, clippy's own suggested idiom). No behavior
  change - `cargo test`: 22/22 passing throughout.

## [0.0.4] - Real v0: JSON/HTTP server mode, plus CM5 deployment

- **`reconcile.rs`** (new) - the real CRDT reconciliation `main.rs`'s
  bare invocation already ran (build cell maps, merge forward/backward,
  check convergence, tick the local Lamport clock) split out into a
  pure `reconcile()` function, unchanged behavior, so both the CLI and a
  real HTTP caller run the exact same merge logic.
- **`server.rs`** (new) - `POST /reconcile` reaches that exact function,
  over a real `tiny_http` server (blocking, no async runtime - same
  convention as `HYDRA-UMC-TWIN`'s own `server.rs`). The scenario
  travels directly in the JSON request body instead of a server-side
  file path. Still a real request/response computation over a scenario
  handed to it, never the live gossip network between cells this
  project's own header comment already documents as a deliberately
  deferred design decision - this does not touch that.
- **`main.rs`** - new `serve` subcommand (`--addr`/`--port`, default
  `127.0.0.1:8112`).
- **`systemd/hydra-umc-swarm-sync.service`** (new) - loopback-only unit
  for `HYDRA-UMC-OS/provisioning/install_swarm_sync.sh` (new, that
  repo), compiled as a release binary, same pattern as
  `install_twin.sh`.
- 6 new tests (`server.rs`'s own `#[cfg(test)]` module, real end-to-end
  HTTP over a raw `TcpStream`) - 22 total.

## [0.0.3] - Real conflict visibility and swarm-scale partition/reconnect proof

- **`src/crdt.rs`** - `LwwMap::merge_report()` (new, alongside the unchanged `merge()`) returns the merged map plus a real, inspectable `MergeConflict` for every key where BOTH sides had a genuinely competing write (not merely a key one side introduced) - which cell's write beat which other cell's, the exact stamps involved, and which value was kept vs. discarded. `merge()` itself stays a pure black box on purpose; `merge_report()` is the opt-in entry point for an operator who wants real visibility into what a reconciliation actually overwrote.
- **`src/main.rs`** - the CLI's forward merge now uses `merge_report()`, so its JSON output gains real `conflicts`/`conflicts_resolved` fields showing exactly which keys were contested and how they were resolved, alongside the unchanged `converged`/`merged_state` fields.
- A new, materially larger simulated-swarm test (`a_four_cell_swarm_converges_after_multiple_partition_and_reconnect_rounds`): 4 cells write independently while fully partitioned, two sub-groups then partially reconnect and keep writing while still isolated from each other, then everyone finally reconnects in three different merge orders (forward, backward, interleaved) - all three converge to the byte-identical final state, including the specific, deterministically-correct winner of a genuinely contested shared key. A materially bigger, multi-round proof of the CRDT's eventual-convergence property than the existing single two-cell merge test.
- 5 new tests (`merge_report`'s own behavior plus the 4-cell simulation) - 16 total, all passing. Verified live against the real release binary and `scenarios/example.json`: the real pre-existing conflict on `cell-a-node-2` (cell-a wrote `"ok"` at time 2, cell-b wrote `"unhealthy"` at time 3) is now reported explicitly, showing cell-b's write correctly winning.

## [0.0.2] - Real CRDT state reconciliation (LWW-Element-Map + Lamport clock)

- **`src/lamport.rs`** - a real Lamport logical clock: `tick()` for a
  local event, `observe(remote)` for the standard Lamport rule on
  receiving a remote timestamp (jump to one past whichever is later).
  This is what backs the CRDT's ordering - not the README's PTP (IEEE
  1588) hardware sync, which needs real NICs/hardware timers to mean
  anything and stays deferred until there's real hardware to validate it
  against.
- **`src/crdt.rs`** - a real LWW-Element-Map: `set`/`get`/`merge`, where
  every entry carries a `(LamportTime, writer_id)` stamp and the higher
  stamp wins a conflict, `writer_id` breaking a true tie deterministically
  (every node resolves the same concurrent conflict the same way without
  coordinating). `merge` is a genuine join over a semilattice (per-key
  max by stamp) - proven, not assumed, by the property tests: merge is
  commutative, associative and idempotent, checked directly rather than
  just exercised on one example. No tombstones/delete support yet - a
  deliberately scoped-out design decision (garbage collection,
  delete-wins vs. add-wins semantics), not bolted on without thinking it
  through.
- **`src/main.rs`** - now a real CLI: loads a multi-cell JSON scenario,
  builds one map per cell from its writes, merges every cell's map both
  left-to-right and right-to-left, and reports `converged: true` only if
  both orders produced the identical final state - the actual CRDT
  property this service depends on, demonstrated on a concrete scenario,
  not just claimed. Also folds the merged state's latest logical time
  into a fresh `LamportClock` and reports `next_local_time` - what a real
  node's very next local write would be stamped with right after
  reconciling, the same mechanism a live daemon would use.
- Added `serde`/`serde_json` as the crate's first real dependencies (for
  scenario I/O) - still no async runtime, no network transport.
- Verified for real: `cargo build`/`cargo build --release` clean; 11
  `cargo test` cases, including direct checks of all three CRDT laws
  (commutativity, associativity, idempotence), a deterministic-tie-break
  test for truly concurrent writes, and a test that simulates exactly the
  README's own rationale - two cells updating their own node's status
  independently while partitioned, then reconciling with no update lost.
  Additionally smoke-tested the compiled release binary end-to-end
  against `scenarios/example.json` - a real cross-cell conflict (two
  cells writing the same key) resolved correctly by timestamp, printed as
  valid JSON with `converged: true`.
- What's still not real, on purpose: PTP (IEEE 1588) hardware clock
  sync, a live gossip/network transport between cells (this is a CLI
  over a JSON scenario file today, not a network service), and
  tombstone/delete support for the CRDT map.

## [0.0.1] - Initial scaffolding

- **`src/main.rs`** - minimal real entry point (prints identity/version/role, exits 0). No swarm-sync logic yet - CRDT-based state reconciliation across multiple HYDRA-UMC cells lands in a later pass.
- **`Cargo.toml`** - crate metadata, no runtime dependencies yet.
- **`build.sh` / `build.bat`**, **`run.sh` / `run.bat`** - `cargo build --release` and run the resulting binary.
