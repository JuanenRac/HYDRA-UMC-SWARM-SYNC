// =============================================================================
// HYDRA-UMC-SWARM-SYNC - src/server.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0 - see LICENSE
// =============================================================================
//! Plain JSON/HTTP surface (`tiny_http`, blocking, no async runtime) -
//! same convention as `HYDRA-UMC-TWIN`'s own `server.rs`. POST /reconcile
//! reaches the exact same `reconcile_with_prior()` the CLI's own bare
//! `reconcile()` delegates to - the scenario travels directly in the
//! JSON request body instead, since a server-side file path only ever
//! made sense for a CLI running on the same machine as the file.
//!
//! This server
//! used to be fully stateless - every /reconcile call started from a
//! blank slate and discarded its own result, so a real running instance
//! never remembered a previous call, and a restart never lost anything
//! because there was never anything to lose. `run()` now holds this
//! node's own real, persistent CRDT state in memory (loaded from
//! `state_path` at startup via `store.rs`, or empty on a real first run)
//! and merges every new scenario INTO it, persisting the result back to
//! disk after each call - `POST /reconcile` twice in a row now actually
//! accumulates, and a restart resumes from where this node left off.

use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;

use serde_json::json;
use tiny_http::{Header, Method, Response, Server};

use crate::crdt::{LwwMap, MergeConflict};
use crate::entries::{
    check_entries, content_problem, merge_entries_in_place, sort_out, state_entries, MergeRequest,
    StampedEntry, DEFAULT_MAX_GENERATION_JUMP,
};
use crate::gossip::{self, Peer};
use crate::reconcile::{check_stamps, reconcile_with_prior, ReconcileError, Scenario};
use crate::retention::DeletedAt;
use crate::store;

/// How many threads serve requests at the same time. A client that announces a body and does not send it holds one of them until its
/// time is up, so there are many more than the merges that can really run together. `GET /health` never waits for one.
const WORKER_THREADS: usize = 64;

/// The longest a request body may take to arrive in all (a single read is already bounded by the 30 s of the connection).
const BODY_DEADLINE: std::time::Duration = std::time::Duration::from_secs(15);

/// A peer that failed this many rounds in a row is counted by `GET /health`.
const FAILING_AFTER_ROUNDS: u64 = 3;

/// The size a page of `GET /state?full=1&limit=N` and a push to a peer stay under.
const PAGE_BYTES: usize = 900 * 1024;

/// The entries asked of a peer in one page.
const PULL_PAGE_ENTRIES: usize = 2_000;

/// `--robot-state-stale-ms`: how old a robot state is before it is reported as stale.
pub const DEFAULT_ROBOT_STATE_STALE_MS: u64 = 60_000;

/// A reconcile scenario is the state of a few cells; a megabyte is far more
/// than a fleet needs and far less than a body that exhausts the memory of a
/// small board. Anything larger is refused with 413 before it is read.
pub const MAX_BODY_BYTES: u64 = 1024 * 1024;

/// True for the addresses that cannot be reached from another machine. Takes
/// a bare host (`127.0.0.1`, `::1`, `localhost`) or a host with a port
/// (`127.0.0.1:8112`, `[::1]:8112`, `localhost:8112`).
pub fn is_loopback_addr(addr: &str) -> bool {
    if let Ok(socket) = addr.parse::<std::net::SocketAddr>() {
        return socket.ip().is_loopback();
    }
    let host = match addr.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') && port.chars().all(|c| c.is_ascii_digit()) => {
            host
        }
        _ => addr,
    };
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.trim_matches(|c| c == '[' || c == ']')
        .parse::<std::net::IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}

/// Why this process must not start: a node that accepts other nodes' state
/// from the network without checking who sends it lets anyone on that
/// network rewrite the swarm's view of itself.
pub fn startup_problem(
    addr: &str,
    shared_secret: Option<&str>,
    allow_anonymous: bool,
) -> Option<String> {
    let has_secret = shared_secret.is_some_and(|s| !s.is_empty());
    if is_loopback_addr(addr) || has_secret || allow_anonymous {
        return None;
    }
    Some(format!(
        "refusing to listen on {addr} without SWARM_SYNC_SHARED_SECRET: set it, bind --addr 127.0.0.1, or pass --allow-anonymous to run an open node on purpose"
    ))
}

/// The shortest shared secret that is not reported as weak.
pub const MIN_SECRET_CHARS: usize = 24;

/// A shared secret shorter than `MIN_SECRET_CHARS` characters is guessable by a machine on the network; the node says so at start, and with
/// `--strict-secret` it does not start. No secret at all is not this function's business (see `startup_problem`).
pub fn weak_secret_problem(shared_secret: Option<&str>) -> Option<String> {
    let secret = shared_secret.filter(|s| !s.is_empty())?;
    if secret.chars().count() >= MIN_SECRET_CHARS {
        return None;
    }
    Some(format!(
        "SWARM_SYNC_SHARED_SECRET has fewer than {MIN_SECRET_CHARS} characters: use a longer random secret"
    ))
}

fn json_header() -> Header {
    Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap()
}

/// Real gap this closes: `/reconcile` and `/state` had no way at all to
/// tell which node (or anyone else on the same LAN) is talking to them -
/// any caller could inject fabricated cell state into another node's own
/// CRDT, or read it. Opt-in via `shared_secret` (see `SWARM_SYNC_SHARED_SECRET`
/// in main.rs): `None` keeps this server's exact prior behavior (no
/// caller authentication at all, matching the LAN-trust posture this
/// project has documented from the start); `Some` requires a matching
/// `Authorization: Bearer <secret>` header on every `/reconcile` and
/// `/state` request, `/stats` stays open unless `--stats-require-secret`
/// is given (it lists the peers of the node, so a node that can be
/// reached beyond its own machine may want it closed too).
fn is_authorized(request: &tiny_http::Request, shared_secret: &Option<String>) -> bool {
    let Some(secret) = shared_secret else {
        return true;
    };
    let presented = request
        .headers()
        .iter()
        .find(|h| {
            h.field
                .as_str()
                .as_str()
                .eq_ignore_ascii_case("Authorization")
        })
        .map(|h| h.value.as_str());
    match presented.and_then(|v| v.strip_prefix("Bearer ")) {
        Some(token) => constant_time_eq(token.as_bytes(), secret.as_bytes()),
        None => false,
    }
}

/// A naive `==` on the raw token would let an attacker measure how many
/// leading bytes matched via response-time differences (a real, if slow,
/// side channel against a long-lived shared secret) - this always
/// compares every byte of the longer operand regardless of where the
/// first mismatch is, and folds a length mismatch into the same
/// constant-time path rather than short-circuiting on it.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let len_ok = a.len() == b.len();
    let compare_len = a.len().max(b.len());
    let mut diff: u8 = if len_ok { 0 } else { 1 };
    for i in 0..compare_len {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= x ^ y;
    }
    diff == 0
}

/// The numbers of this service for `GET /metrics` (see `service_metrics.rs`).
static METRICS: crate::service_metrics::ServiceMetrics =
    crate::service_metrics::ServiceMetrics::new("hydra-umc-swarm-sync");

fn write_json(request: tiny_http::Request, status: u16, body: &serde_json::Value) {
    METRICS.count(status);
    let text = body.to_string();
    let response = Response::from_string(text)
        .with_status_code(status)
        .with_header(json_header());
    let _ = request.respond(response);
}

pub fn bind(addr: &str) -> std::io::Result<Server> {
    Server::http(addr).map_err(std::io::Error::other)
}

/// Real per-node persistence, opt-in: `state_path` given loads/saves this
/// node's own state to that real file (see store.rs); `None` keeps this
/// server's own memory-only behavior for the lifetime of the process (a
/// real, supported mode - a short-lived test/demo instance with nothing
/// worth surviving a restart), same as before this pass, just no longer
/// the only mode.
/// What this node can say about its own synchronization: how many
/// reconciliations it completed, how many conflicts they resolved, when the
/// last one finished and which write won the most recent conflict.
#[derive(Default)]
struct SyncEvidence {
    reconciles: u64,
    /// Merges of stamped entries (from a peer or from `POST /merge`).
    merges: u64,
    conflicts_total: u64,
    /// Tombstones dropped because they were older than the retention window.
    tombstones_purged: u64,
    last_reconcile_ms: Option<u64>,
    last_conflict: Option<serde_json::Value>,
    /// The most recent conflicts that were resolved, oldest first, at most
    /// `CONFLICT_HISTORY` of them (`GET /conflicts`).
    history: std::collections::VecDeque<serde_json::Value>,
}

/// How many resolved conflicts a node remembers; older ones are forgotten
/// first, `conflictsResolved` keeps counting all of them.
const CONFLICT_HISTORY: usize = 200;

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl SyncEvidence {
    /// Remembers every conflict a reconcile or a merge resolved: the key, the
    /// writer whose value was kept and the writer whose value was dropped.
    fn record_conflicts(&mut self, conflicts: &[MergeConflict<String, String>], at_ms: u64) {
        for conflict in conflicts {
            let (winner, loser) = if conflict.kept_remote {
                (conflict.remote_writer, conflict.local_writer)
            } else {
                (conflict.local_writer, conflict.remote_writer)
            };
            let entry = json!({
                "key": conflict.key,
                "winnerWriter": winner,
                "loserWriter": loser,
                "atMs": at_ms,
            });
            self.last_conflict = Some(json!({
                "key": conflict.key,
                "winnerWriter": winner,
                "loserWriter": loser,
            }));
            if self.history.len() == CONFLICT_HISTORY {
                self.history.pop_front();
            }
            self.history.push_back(entry);
        }
    }

    /// The newest `limit` resolved conflicts, newest first.
    fn conflicts_json(&self, limit: usize) -> serde_json::Value {
        let newest: Vec<&serde_json::Value> = self.history.iter().rev().take(limit).collect();
        json!({
            "conflictsResolved": self.conflicts_total,
            "remembered": self.history.len(),
            "conflicts": newest,
        })
    }

    fn to_json(&self, now: u64) -> serde_json::Value {
        json!({
            "reconciles": self.reconciles,
            "merges": self.merges,
            "conflictsResolved": self.conflicts_total,
            "tombstonesPurged": self.tombstones_purged,
            "lastReconcileAgeMs": self.last_reconcile_ms.map(|t| now.saturating_sub(t)),
            "lastConflict": self.last_conflict,
        })
    }
}

/// What every worker shares: the node's CRDT state and its sync evidence.
/// A reconcile holds the state lock from the merge until the new state is on
/// disk, so two requests can never persist over each other.
struct Shared {
    state: Mutex<LwwMap<String, String>>,
    evidence: Mutex<SyncEvidence>,
    state_path: Option<PathBuf>,
    /// persist only the changed entries in a journal, folded into a new snapshot past this many bytes; None (the default): the whole state every time
    journal_max_bytes: Option<u64>,
    stats_require_secret: bool,
    shared_secret: Option<String>,
    /// the secret of the exchange between peers, when it is separate from the shared one
    peer_secret: Option<String>,
    max_time_jump: u64,
    max_generation_jump: u64,
    gossip: Mutex<Vec<PeerEvidence>>,
    /// the clock measurements; None while they are off (then GET /time answers like an unknown path)
    clock: Option<Mutex<Vec<ClockPeerEvidence>>>,
    /// whether `GET /metrics` is open (the `metrics` section of the configuration file)
    metrics: bool,
    /// the retention window of tombstones in ms; None (the default) keeps them for ever
    retention_ms: Option<u64>,
    /// when each tombstone was deleted (only filled with a window on; see retention.rs)
    deleted_at: Mutex<DeletedAt>,
    /// the signing key of HYDRA-UMC-SERVER: the writer of a `/reconcile` is then fixed by the token (see node_writer.rs)
    identity_key: Option<Vec<u8>>,
    /// set while a node that started empty with `--bootstrap` has not yet taken the state of a peer
    bootstrap: AtomicBool,
    robot_stale_ms: u64,
}

/// What this node knows of its exchange with one peer.
struct PeerEvidence {
    address: String,
    rounds: u64,
    last_ok_ms: Option<u64>,
    last_error: Option<String>,
    entries_pulled: u64,
    entries_pushed: u64,
    failures_in_a_row: u64,
    /// entries of this peer that could not be merged and were left out, in all the rounds
    entries_set_aside: u64,
}

/// The peers this node asks for their state, and how.
#[derive(Clone)]
pub struct GossipConfig {
    pub peers: Vec<Peer>,
    pub interval: std::time::Duration,
    /// Also send this node's state to each peer (`POST /merge`) after pulling theirs.
    pub push: bool,
}

/// What `run_with` takes besides the socket and the state.
#[derive(Clone)]
pub struct Extra {
    pub max_generation_jump: u64,
    pub gossip: Option<GossipConfig>,
    /// the measurement of the clock of the peers and the route GET /time; None (the default) keeps both off
    pub clock: Option<ClockSync>,
    /// `GET /metrics` answers only with this (off by default: the route answers like an unknown path)
    pub metrics: bool,
    /// Drop a tombstone once it was deleted more than this many milliseconds ago (off by default; see retention.rs for the risk)
    pub tombstone_retention_ms: Option<u64>,
    /// The signing key of HYDRA-UMC-SERVER (`--identity-key-file`). With it `POST /reconcile` needs a signed token of a user who may write, and every cell must name
    /// the writer of that user (`node_writer::writer_for`). None (the default): the earlier rules, the writer is what the client says.
    pub identity_key: Option<Vec<u8>>,
    /// Keep a journal of the changed entries next to the state file instead of writing the whole state on every merge (`--journal-max-bytes`,
    /// off by default). The journal is folded into a new snapshot once it is longer than this many bytes.
    pub journal_max_bytes: Option<u64>,
    /// With a shared secret set, `GET /stats` needs it too (`--stats-require-secret`, off by default: `/stats` is open, as it always was). It lists the address of
    /// every peer, its last error and its counters. Without a shared secret there is nothing to present and the flag has no effect.
    pub stats_require_secret: bool,
    /// A secret for the exchange between peers only (`SWARM_SYNC_PEER_SECRET`). When set, `POST /merge` and `GET /state?full=1` accept it and nothing else (the shared
    /// secret stops being enough for those two routes), and this node's own gossip presents it. None (the default): the shared secret covers them, as before.
    pub peer_secret: Option<String>,
    /// `--bootstrap`: a node that starts with an empty state takes the first state of a peer whatever its times and generations are.
    pub bootstrap: bool,
    /// `--robot-state-stale-ms`: how old a robot state is before `GET /state?ages=1` and `GET /stats` call it stale.
    pub robot_state_stale_ms: u64,
}

/// The clock measurements: how, and against which peers.
#[derive(Clone)]
pub struct ClockSync {
    pub config: crate::clocksync::ClockConfig,
    pub peers: Vec<Peer>,
}

/// What this node measured of the clock of one peer.
struct ClockPeerEvidence {
    address: String,
    clock: crate::clocksync::PeerClock,
    last_ok_ms: Option<u64>,
    last_error: Option<String>,
}

impl Default for Extra {
    fn default() -> Self {
        Extra {
            peer_secret: None,
            max_generation_jump: DEFAULT_MAX_GENERATION_JUMP,
            gossip: None,
            clock: None,
            metrics: false,
            tombstone_retention_ms: None,
            identity_key: None,
            journal_max_bytes: None,
            stats_require_secret: false,
            bootstrap: false,
            robot_state_stale_ms: DEFAULT_ROBOT_STATE_STALE_MS,
        }
    }
}

/// Serves requests until the listener closes. `initial_state` is what the
/// caller loaded from `state_path` (main.rs reads it before binding, so a
/// state file that cannot be read stops the start instead of leaving a
/// listening process that exits with success). Requests are served by a
/// small pool of workers: a client that uploads slowly holds one worker,
/// not the node. `max_time_jump` bounds how far ahead of the newest time in
/// the state a single write may be (see `reconcile::check_stamps`).
#[cfg(test)]
pub fn run(
    server: Server,
    initial_state: LwwMap<String, String>,
    state_path: Option<PathBuf>,
    shared_secret: Option<String>,
    max_time_jump: u64,
) {
    run_with(
        server,
        initial_state,
        state_path,
        shared_secret,
        max_time_jump,
        Extra::default(),
    );
}

/// `run`, with the bound on generations and the gossip client.
pub fn run_with(
    server: Server,
    initial_state: LwwMap<String, String>,
    state_path: Option<PathBuf>,
    shared_secret: Option<String>,
    max_time_jump: u64,
    extra: Extra,
) {
    METRICS.start();
    let peers: Vec<PeerEvidence> = extra
        .gossip
        .as_ref()
        .map(|g| {
            g.peers
                .iter()
                .map(|p| PeerEvidence {
                    address: format!("{}{}", p.host_port, p.prefix),
                    rounds: 0,
                    last_ok_ms: None,
                    last_error: None,
                    entries_pulled: 0,
                    entries_pushed: 0,
                    failures_in_a_row: 0,
                    entries_set_aside: 0,
                })
                .collect()
        })
        .unwrap_or_default();
    let bootstrap = extra.bootstrap && initial_state.max_time().is_none();
    let shared = Arc::new(Shared {
        bootstrap: AtomicBool::new(bootstrap),
        robot_stale_ms: extra.robot_state_stale_ms,
        state: Mutex::new(initial_state),
        evidence: Mutex::new(SyncEvidence::default()),
        state_path,
        journal_max_bytes: extra.journal_max_bytes,
        stats_require_secret: extra.stats_require_secret,
        shared_secret,
        peer_secret: extra.peer_secret.clone(),
        max_time_jump,
        max_generation_jump: extra.max_generation_jump,
        gossip: Mutex::new(peers),
        metrics: extra.metrics,
        retention_ms: extra.tombstone_retention_ms,
        deleted_at: Mutex::new(DeletedAt::default()),
        identity_key: extra.identity_key.clone(),
        clock: extra.clock.as_ref().map(|c| {
            Mutex::new(
                c.peers
                    .iter()
                    .map(|p| ClockPeerEvidence {
                        address: format!("{}{}", p.host_port, p.prefix),
                        clock: crate::clocksync::PeerClock::default(),
                        last_ok_ms: None,
                        last_error: None,
                    })
                    .collect(),
            )
        }),
    });
    if let Some(retention_ms) = extra.tombstone_retention_ms {
        note_deletions(&shared, &shared.state.lock().unwrap(), &[]);
        let shared = Arc::clone(&shared);
        thread::spawn(move || retention_loop(&shared, retention_ms));
    }
    if let Some(clock) = extra.clock.clone() {
        let shared = Arc::clone(&shared);
        thread::spawn(move || clock_loop(&shared, &clock));
    }
    if let Some(config) = extra.gossip {
        let shared = Arc::clone(&shared);
        thread::spawn(move || gossip_loop(&shared, &config));
    }
    let address = Arc::new(server.server_addr());
    let (queue, waiting) = mpsc::channel::<tiny_http::Request>();
    let waiting = Arc::new(Mutex::new(waiting));
    for _ in 0..WORKER_THREADS {
        let waiting = Arc::clone(&waiting);
        let address = Arc::clone(&address);
        let shared = Arc::clone(&shared);
        thread::spawn(move || {
            let requests = std::iter::from_fn(|| waiting.lock().unwrap().recv().ok());
            serve(requests, &address, &shared);
        });
    }
    for request in server.incoming_requests() {
        // the health check never queues behind the other routes
        if request.method() == &Method::Get && request.url().split('?').next() == Some("/health") {
            let address = Arc::clone(&address);
            let shared = Arc::clone(&shared);
            thread::spawn(move || serve(std::iter::once(request), &address, &shared));
        } else if queue.send(request).is_err() {
            break;
        }
    }
}

/// Reads at most `limit` bytes of a body, giving up once `deadline` has passed since the first read.
fn read_within(
    reader: &mut dyn Read,
    limit: u64,
    deadline: std::time::Duration,
) -> std::io::Result<Vec<u8>> {
    let started = std::time::Instant::now();
    let mut out = Vec::new();
    let mut buffer = [0; 8 * 1024];
    while (out.len() as u64) < limit {
        if started.elapsed() > deadline {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        let wanted = (limit - out.len() as u64).min(buffer.len() as u64) as usize;
        match reader.read(&mut buffer[..wanted])? {
            0 => break,
            n => out.extend_from_slice(&buffer[..n]),
        }
    }
    Ok(out)
}

fn serve(
    requests: impl Iterator<Item = tiny_http::Request>,
    address: &tiny_http::ListenAddr,
    shared: &Shared,
) {
    for request in requests {
        // only the shared secret closes the reads: with the key of the SERVER alone they stay open, so the Host check stays on
        let credential = shared.shared_secret.is_some();
        let Some(mut request) = crate::host_guard::screen(request, address, credential) else {
            continue;
        };
        let path = request.url().split('?').next().unwrap_or("").to_string();

        // the numbers of the service: closed unless the configuration opens them (then `404`); with the shared secret set (like /state) the caller
        // presents it (401 without), without one only a caller on this machine may read them; never a key, a value or an address
        if crate::service_metrics::is_metrics_request(&request) {
            if !shared.metrics {
                write_json(request, 404, &json!({"error": "not found"}));
                continue;
            }
            let allowed = if shared.shared_secret.is_some() {
                is_authorized(&request, &shared.shared_secret)
            } else {
                request.remote_addr().is_some_and(|a| a.ip().is_loopback())
            };
            let checks = [
                ("state", !shared.state.is_poisoned()),
                ("evidence", !shared.evidence.is_poisoned()),
            ];
            METRICS.respond(request, env!("CARGO_PKG_VERSION"), allowed, &checks);
            continue;
        }

        if path == "/health" && request.method() == &Method::Get {
            let (peers, failing) = {
                let peers = shared.gossip.lock().unwrap();
                let failing = peers
                    .iter()
                    .filter(|p| p.failures_in_a_row >= FAILING_AFTER_ROUNDS)
                    .count();
                (peers.len(), failing)
            };
            write_json(
                request,
                200,
                &json!({
                    "status": "ok",
                    "name": "HYDRA-UMC-SWARM-SYNC",
                    "version": env!("CARGO_PKG_VERSION"),
                    "replication": {"peers": peers, "failingPeers": failing},
                }),
            );
            continue;
        }
        if path == "/stats" && request.method() == &Method::Get {
            if shared.stats_require_secret && !is_authorized(&request, &shared.shared_secret) {
                write_json(
                    request,
                    401,
                    &json!({"error": "missing or invalid Authorization: Bearer <token>"}),
                );
                continue;
            }
            let sync = shared.evidence.lock().unwrap().to_json(now_ms());
            let robots = robot_ages(shared, now_ms());
            let stale: Vec<&String> = robots
                .iter()
                .filter(|(_, (_, stale))| *stale)
                .map(|(key, _)| key)
                .collect();
            write_json(
                request,
                200,
                &json!({
                    "role": "CRDT swarm state reconciliation",
                    "persistent": shared.state_path.is_some(),
                    "sync": sync,
                    "peers": peers_json(shared, now_ms()),
                    "clock": clock_json(shared, now_ms()),
                    "robots": {"count": robots.len(), "stale": stale},
                }),
            );
            continue;
        }
        if path == "/time" && request.method() == &Method::Get {
            if shared.clock.is_none() {
                write_json(request, 404, &json!({"error": "not found"}));
                continue;
            }
            // taken as early as the request is seen, and again just before it is answered
            let recv_us = crate::clocksync::now_us();
            if !is_authorized(&request, &shared.shared_secret) {
                write_json(
                    request,
                    401,
                    &json!({"error": "missing or invalid Authorization: Bearer <token>"}),
                );
                continue;
            }
            let send_us = crate::clocksync::now_us();
            write_json(
                request,
                200,
                &json!({"recv_us": recv_us, "send_us": send_us}),
            );
            continue;
        }
        if path == "/conflicts" && request.method() == &Method::Get {
            if !is_authorized(&request, &shared.shared_secret) {
                write_json(
                    request,
                    401,
                    &json!({"error": "missing or invalid Authorization: Bearer <token>"}),
                );
                continue;
            }
            let limit = request
                .url()
                .split_once('?')
                .and_then(|(_, q)| q.split('&').find_map(|p| p.strip_prefix("limit=")))
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(CONFLICT_HISTORY)
                .clamp(1, CONFLICT_HISTORY);
            let body = shared.evidence.lock().unwrap().conflicts_json(limit);
            write_json(request, 200, &body);
            continue;
        }
        if path == "/state" && request.method() == &Method::Get {
            let full = request
                .url()
                .split_once('?')
                .is_some_and(|(_, q)| q.split('&').any(|p| p == "full=1"));
            let secret = if full && shared.peer_secret.is_some() {
                &shared.peer_secret
            } else {
                &shared.shared_secret
            };
            if !is_authorized(&request, secret) {
                write_json(
                    request,
                    401,
                    &json!({"error": "missing or invalid Authorization: Bearer <token>"}),
                );
                continue;
            }
            if request
                .url()
                .split_once('?')
                .is_some_and(|(_, q)| q.split('&').any(|p| p == "full=1"))
            {
                // every entry with its stamp, tombstones included: what a peer needs to merge
                let mut entries =
                    with_deletion_times(shared, state_entries(&shared.state.lock().unwrap()));
                // `limit` asks for a page (with `next` while there is more); without it the answer is the whole state, as before
                let query = request.url().split_once('?').map_or("", |(_, q)| q);
                let param = |name: &str| query.split('&').find_map(|p| p.strip_prefix(name));
                let Some(limit) = param("limit=").and_then(|v| v.parse::<usize>().ok()) else {
                    write_json(request, 200, &json!({ "entries": entries }));
                    continue;
                };
                if let Some(after) = param("after=").and_then(decode_hex_text) {
                    entries.retain(|e| e.key > after);
                }
                let count = page_length(&entries, limit.max(1));
                let next =
                    (count < entries.len()).then(|| encode_hex_text(&entries[count - 1].key));
                entries.truncate(count);
                write_json(request, 200, &json!({ "entries": entries, "next": next }));
                continue;
            }
            let snapshot = shared.state.lock().unwrap().snapshot();
            if request
                .url()
                .split_once('?')
                .is_some_and(|(_, q)| q.split('&').any(|p| p == "ages=1"))
            {
                let robots: serde_json::Map<String, serde_json::Value> =
                    robot_ages(shared, now_ms())
                        .into_iter()
                        .map(|(key, (age, stale))| (key, json!({"ageMs": age, "stale": stale})))
                        .collect();
                write_json(
                    request,
                    200,
                    &json!({"values": snapshot, "robots": robots, "staleAfterMs": shared.robot_stale_ms}),
                );
                continue;
            }
            write_json(request, 200, &json!(snapshot));
            continue;
        }
        if !matches!(path.as_str(), "/reconcile" | "/merge") || request.method() != &Method::Post {
            write_json(request, 404, &json!({"error": "not found"}));
            continue;
        }
        // With the key of the SERVER the writer of a /reconcile is fixed by its token; a /merge would let any caller write as any writer, so
        // with no secret for it the route is closed.
        if path == "/merge"
            && shared.identity_key.is_some()
            && shared.shared_secret.is_none()
            && shared.peer_secret.is_none()
        {
            write_json(
                request,
                403,
                &json!({"error": "POST /merge needs SWARM_SYNC_SHARED_SECRET or SWARM_SYNC_PEER_SECRET when --identity-key-file is set"}),
            );
            continue;
        }
        // With the key of the SERVER a /reconcile is the write of one identified node: its token, not the shared secret, says who it is (a /merge is
        // the exchange between peers and keeps the shared secret).
        let mut writer_identity: Option<crate::server_identity::Identity> = None;
        if let (Some(key), "/reconcile") = (&shared.identity_key, path.as_str()) {
            match bearer_identity(&request, key) {
                Ok(identity) if identity.can_write() => writer_identity = Some(identity),
                Ok(_) => {
                    write_json(request, 403, &json!({"error": "a viewer may not write"}));
                    continue;
                }
                Err(reason) => {
                    write_json(request, 401, &json!({"error": reason}));
                    continue;
                }
            }
        } else if !is_authorized(
            &request,
            if path == "/merge" && shared.peer_secret.is_some() {
                &shared.peer_secret
            } else {
                &shared.shared_secret
            },
        ) {
            write_json(
                request,
                401,
                &json!({"error": "missing or invalid Authorization: Bearer <token>"}),
            );
            continue;
        }

        // a body that announces more than the limit is refused before any of
        // it is read
        if request
            .body_length()
            .is_some_and(|len| len as u64 > MAX_BODY_BYTES)
        {
            write_json(
                request,
                413,
                &json!({"error": format!("request body is larger than {MAX_BODY_BYTES} bytes")}),
            );
            continue;
        }
        let read =
            read_within(request.as_reader(), MAX_BODY_BYTES + 1, BODY_DEADLINE).and_then(|bytes| {
                String::from_utf8(bytes).map_err(|_| std::io::ErrorKind::InvalidData.into())
            });
        let raw = match read {
            Ok(raw) if raw.len() as u64 > MAX_BODY_BYTES => {
                write_json(
                    request,
                    413,
                    &json!({"error": format!("request body is larger than {MAX_BODY_BYTES} bytes")}),
                );
                continue;
            }
            Ok(raw) => raw,
            Err(e) => {
                write_json(
                    request,
                    400,
                    &json!({"error": format!("could not read request body: {e}")}),
                );
                continue;
            }
        };

        if path == "/merge" {
            let merge: MergeRequest = match serde_json::from_str(&raw) {
                Ok(m) => m,
                Err(e) => {
                    write_json(
                        request,
                        400,
                        &json!({"error": format!("malformed merge JSON: {e}")}),
                    );
                    continue;
                }
            };
            let (status, body) = merge_request(shared, &merge.entries);
            write_json(request, status, &body);
            continue;
        }

        let scenario: Scenario = match serde_json::from_str(&raw) {
            Ok(s) => s,
            Err(e) => {
                write_json(
                    request,
                    400,
                    &json!({"error": format!("malformed scenario JSON: {e}")}),
                );
                continue;
            }
        };

        if let Some(identity) = &writer_identity {
            let expected = crate::node_writer::writer_for(&identity.username);
            if let Some(cell) = scenario.cells.iter().find(|c| c.writer != expected) {
                write_json(
                    request,
                    403,
                    &json!({
                        "error": format!(
                            "the cell {:?} names the writer {} but the token of {:?} is the writer {expected}",
                            cell.id, cell.writer, identity.username
                        ),
                        "writer": expected,
                    }),
                );
                continue;
            }
        }

        let (status, body) = reconcile_request(shared, &scenario);
        write_json(request, status, &body);
    }
}

/// The identity in the signed token of HYDRA-UMC-SERVER that the request carries as its bearer, or why there is none.
fn bearer_identity(
    request: &tiny_http::Request,
    key: &[u8],
) -> Result<crate::server_identity::Identity, &'static str> {
    let presented = request
        .headers()
        .iter()
        .find(|h| {
            h.field
                .as_str()
                .as_str()
                .eq_ignore_ascii_case("Authorization")
        })
        .map(|h| h.value.as_str());
    match presented.and_then(|v| v.strip_prefix("Bearer ")) {
        Some(token) => crate::server_identity::verify_token(
            token.trim(),
            key,
            crate::server_identity::now_seconds(),
        ),
        None => Err("a signed token of HYDRA-UMC-SERVER is required"),
    }
}

/// Merges `scenario` into the node's state, persists the result and answers
/// with the status and body to send.
fn reconcile_request(shared: &Shared, scenario: &Scenario) -> (u16, serde_json::Value) {
    let mut state = shared.state.lock().unwrap();
    if let Err(e) = check_stamps(scenario, state.max_time(), shared.max_time_jump) {
        return error_response(&e);
    }
    for cell in &scenario.cells {
        for write in &cell.writes {
            let value = (!write.deleted).then_some(write.value.as_str());
            if let Some(reason) = content_problem(&write.key, value) {
                return error_response(&ReconcileError::InvalidEntry {
                    key: write.key.chars().take(64).collect(),
                    reason: reason.to_string(),
                });
            }
        }
        for write in cell.writes.iter().filter(|w| !w.deleted) {
            if let Err(reason) = crate::typed::check_value(&write.key, &write.value) {
                return error_response(&ReconcileError::InvalidEntry {
                    key: write.key.chars().take(64).collect(),
                    reason,
                });
            }
            let required = crate::typed::required_generation(&write.key, &write.value)
                .ok()
                .flatten();
            let problem = match (required, write.generation) {
                (Some(r), Some(g)) if r == g => None,
                (Some(r), Some(g)) => Some(format!(
                    "the generation of a record is its attempt plus one ({r}), not {g}"
                )),
                (Some(r), None) => Some(format!(
                    "a mission or a zone reservation needs \"generation\": {r} (its attempt plus one)"
                )),
                (None, Some(_)) => {
                    Some("generation is only for missions and zone reservations".to_string())
                }
                (None, None) => None,
            };
            if let Some(reason) = problem {
                return error_response(&ReconcileError::InvalidEntry {
                    key: write.key.chars().take(64).collect(),
                    reason,
                });
            }
            if let Some(reason) = write_conflict(&state, &write.key, &write.value, now_ms()) {
                return (409, json!({"error": reason, "key": write.key}));
            }
        }
    }
    match reconcile_with_prior(scenario, state.clone()) {
        Ok((output, merged)) => {
            // a reservation that lost was not granted: answering 200 would tell its writer that it holds the zone
            let lost = scenario
                .cells
                .iter()
                .flat_map(|c| &c.writes)
                .filter(|w| !w.deleted && w.key.starts_with(crate::typed::ZONE_PREFIX))
                .find(|w| merged.get(&w.key) != Some(&w.value));
            if let Some(write) = lost {
                return (
                    409,
                    json!({"error": "the reservation was not granted: the node holds a newer one", "key": write.key}),
                );
            }
            // Persist BEFORE responding success - a caller told "200
            // OK, merged" must be able to trust this node's own next
            // /reconcile (or a restart) actually remembers it. A
            // real save failure is a real 500, not a silent "it
            // worked" that quietly didn't.
            if let Some(path) = &shared.state_path {
                if let Err(e) = store::persist(path, &state, &merged, shared.journal_max_bytes) {
                    return (
                        500,
                        json!({"error": format!("merged successfully but could not persist state to {path:?}: {e}")}),
                    );
                }
            }
            *state = merged;
            note_deletions(shared, &state, &[]);
            drop(state);
            let mut evidence = shared.evidence.lock().unwrap();
            evidence.reconciles += 1;
            evidence.conflicts_total += output.conflicts_resolved as u64;
            evidence.last_reconcile_ms = Some(now_ms());
            let at = now_ms();
            evidence.record_conflicts(&output.conflicts, at);
            (200, serde_json::to_value(&output).unwrap())
        }
        Err(e) => error_response(&e),
    }
}

/// Why a write of `/reconcile` must not be taken, seen against what the node holds: a zone that somebody else still holds, or a robot
/// state older than the one stored.
fn write_conflict(
    state: &LwwMap<String, String>,
    key: &str,
    value: &str,
    now: u64,
) -> Option<String> {
    let held = state.get(&key.to_string())?;
    let field = |text: &str, name: &str| -> Option<serde_json::Value> {
        serde_json::from_str::<serde_json::Value>(text)
            .ok()?
            .get(name)
            .cloned()
    };
    if key.starts_with(crate::typed::ZONE_PREFIX) {
        let expires = field(held, "expires_at_ms")?.as_u64()?;
        let same_holder = field(held, "holder") == field(value, "holder");
        let newer_attempt = field(value, "attempt")?.as_u64() > field(held, "attempt")?.as_u64();
        return (expires > now && !same_holder && !newer_attempt).then(|| {
            "the zone is reserved by another holder and the reservation has not expired".to_string()
        });
    }
    if key.starts_with(crate::typed::ROBOT_STATE_PREFIX) {
        let stored = crate::typed::updated_at_ms(held)?;
        let written = crate::typed::updated_at_ms(value)?;
        return (written < stored)
            .then(|| "updated_at_utc is older than the state this node holds".to_string());
    }
    None
}

/// The age of every robot state, by key, and whether it is older than the limit.
fn robot_ages(shared: &Shared, now: u64) -> std::collections::BTreeMap<String, (u64, bool)> {
    shared
        .state
        .lock()
        .unwrap()
        .snapshot()
        .into_iter()
        .filter(|(key, _)| key.starts_with(crate::typed::ROBOT_STATE_PREFIX))
        .filter_map(|(key, value)| {
            let age = now.saturating_sub(crate::typed::updated_at_ms(&value)?);
            Some((key, (age, age > shared.robot_stale_ms)))
        })
        .collect()
}

fn encode_hex_text(text: &str) -> String {
    text.bytes().map(|b| format!("{b:02x}")).collect()
}

fn decode_hex_text(hex: &str) -> Option<String> {
    if hex.len() % 2 != 0 || !hex.is_ascii() {
        return None;
    }
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16))
        .collect::<Result<Vec<u8>, _>>()
        .ok()?;
    String::from_utf8(bytes).ok()
}

/// How many of the first `entries` go in one page: at most `limit` and about `PAGE_BYTES`, and always at least one.
fn page_length(entries: &[StampedEntry], limit: usize) -> usize {
    let mut bytes = 0;
    let mut count = 0;
    for entry in entries.iter().take(limit.min(crate::entries::MAX_ENTRIES)) {
        bytes += serde_json::to_string(entry).map_or(0, |text| text.len() + 1);
        if count > 0 && bytes > PAGE_BYTES {
            break;
        }
        count += 1;
    }
    count
}

/// Merges stamped entries (from a peer or `POST /merge`) into the node's state, persists the result and answers with the status and body.
fn merge_request(shared: &Shared, entries: &[StampedEntry]) -> (u16, serde_json::Value) {
    merge_within(
        shared,
        entries,
        shared.max_time_jump,
        shared.max_generation_jump,
    )
}

/// `merge_request` with the bounds given: a node that is taking its first state from a peer has none.
fn merge_within(
    shared: &Shared,
    entries: &[StampedEntry],
    max_time_jump: u64,
    max_generation_jump: u64,
) -> (u16, serde_json::Value) {
    let mut state = shared.state.lock().unwrap();
    if let Err(e) = check_entries(entries, &state, max_time_jump, max_generation_jump) {
        return error_response(&e);
    }
    // only the keys of the request can change: their entries are kept so that a state that cannot be written down is put back as it was
    let request_keys: Vec<String> = entries.iter().map(|e| e.key.clone()).collect();
    let saved = state.save_keys(&request_keys);
    match merge_entries_in_place(entries, &mut state) {
        Ok((output, changed)) => {
            if let Some(path) = &shared.state_path {
                if let Err(e) =
                    store::persist_changed(path, &state, &changed, shared.journal_max_bytes)
                {
                    state.restore_keys(saved);
                    return (
                        500,
                        json!({"error": format!("merged successfully but could not persist state to {path:?}: {e}")}),
                    );
                }
            }
            note_deletions(shared, &state, entries);
            drop(state);
            let mut evidence = shared.evidence.lock().unwrap();
            evidence.merges += 1;
            evidence.conflicts_total += output.conflicts_resolved as u64;
            evidence.last_reconcile_ms = Some(now_ms());
            let at = now_ms();
            evidence.record_conflicts(&output.conflicts, at);
            (200, serde_json::to_value(&output).unwrap())
        }
        Err(e) => error_response(&e),
    }
}

fn peers_json(shared: &Shared, now: u64) -> serde_json::Value {
    let peers = shared.gossip.lock().unwrap();
    json!(peers
        .iter()
        .map(|p| json!({
            "peer": p.address,
            "rounds": p.rounds,
            "lastOkAgeMs": p.last_ok_ms.map(|t| now.saturating_sub(t)),
            "lastError": p.last_error,
            "entriesPulled": p.entries_pulled,
            "entriesPushed": p.entries_pushed,
            "failuresInARow": p.failures_in_a_row,
            "entriesSetAside": p.entries_set_aside,
        }))
        .collect::<Vec<_>>())
}

/// Pulls the state of one peer page by page and merges what can be merged. Returns (pulled, set aside, why the first was).
fn pull_peer(
    shared: &Shared,
    peer: &Peer,
    token: Option<&str>,
) -> Result<(u64, u64, Option<String>), String> {
    let bootstrap = shared.bootstrap.load(Ordering::SeqCst);
    let (time_jump, generation_jump) = if bootstrap {
        // an empty node has nothing to measure a jump from; the very end of the clock stays refused
        (u64::MAX - 2, u64::MAX - 2)
    } else {
        (shared.max_time_jump, shared.max_generation_jump)
    };
    let (mut pulled, mut set_aside, mut first_reason) = (0, 0, None);
    let mut after: Option<String> = None;
    loop {
        let (entries, next) = gossip::pull_page(peer, token, PULL_PAGE_ENTRIES, after.as_deref())?;
        pulled += entries.len() as u64;
        let (good, refused, reason) = sort_out(
            entries,
            &shared.state.lock().unwrap(),
            time_jump,
            generation_jump,
        );
        set_aside += refused as u64;
        first_reason = first_reason.or(reason);
        for chunk in good.chunks(crate::entries::MAX_ENTRIES) {
            let (status, body) = merge_within(shared, chunk, time_jump, generation_jump);
            if status != 200 {
                return Err(format!(
                    "the state of {} was not merged: {}",
                    peer.host_port,
                    body["error"].as_str().unwrap_or("refused")
                ));
            }
        }
        // a peer that answers the same page again would hold the round for ever
        if next.is_none() || next == after {
            break;
        }
        after = next;
    }
    if bootstrap && pulled > 0 {
        shared.bootstrap.store(false, Ordering::SeqCst);
    }
    Ok((pulled, set_aside, first_reason))
}

/// Sends this node's state in pages a peer accepts. A page that is refused does not stop the ones after it.
fn push_peer(shared: &Shared, peer: &Peer, token: Option<&str>) -> Result<u64, String> {
    let mut ours = with_deletion_times(shared, state_entries(&shared.state.lock().unwrap()));
    // what no node can take (kept from before these limits existed) is not worth a refused page
    ours.retain(|e| content_problem(&e.key, e.value.as_deref()).is_none());
    let (mut pushed, mut failure) = (0, None);
    let mut rest = ours.as_slice();
    while !rest.is_empty() {
        let (page, later) = rest.split_at(page_length(rest, crate::entries::MAX_ENTRIES));
        match gossip::push(peer, token, page) {
            Ok(()) => pushed += page.len() as u64,
            Err(e) => {
                failure.get_or_insert(e);
            }
        }
        rest = later;
    }
    match failure {
        Some(e) => Err(e),
        None => Ok(pushed),
    }
}

/// One round with every peer: pull their state and merge it, then (if asked) send ours. A peer that cannot be reached or whose state is
/// refused is recorded and the round goes on with the next.
fn gossip_round(shared: &Shared, config: &GossipConfig) {
    // the exchange between peers presents the peer secret when there is one
    let token = shared
        .peer_secret
        .as_deref()
        .or(shared.shared_secret.as_deref());
    for (index, peer) in config.peers.iter().enumerate() {
        let outcome = pull_peer(shared, peer, token).and_then(|(pulled, set_aside, reason)| {
            let pushed = if config.push {
                push_peer(shared, peer, token)?
            } else {
                0
            };
            Ok((pulled, pushed, set_aside, reason))
        });
        let mut peers = shared.gossip.lock().unwrap();
        let evidence = &mut peers[index];
        evidence.rounds += 1;
        match outcome {
            Ok((pulled, pushed, set_aside, reason)) => {
                evidence.last_ok_ms = Some(now_ms());
                evidence.last_error = reason
                    .map(|why| format!("{set_aside} entries were not merged, the first: {why}"));
                evidence.failures_in_a_row = 0;
                evidence.entries_pulled += pulled;
                evidence.entries_pushed += pushed;
                evidence.entries_set_aside += set_aside;
            }
            Err(e) => {
                eprintln!("[swarm-sync] gossip with {}: {e}", evidence.address);
                evidence.last_error = Some(e);
                evidence.failures_in_a_row += 1;
            }
        }
    }
}

/// The clock measurements for `GET /stats`: `null` while they are off. Offsets are how far each peer's clock is ahead of this node's,
/// from the probe with the smallest round trip of the window; everything in microseconds.
fn clock_json(shared: &Shared, now: u64) -> serde_json::Value {
    let Some(clock) = &shared.clock else {
        return serde_json::Value::Null;
    };
    let peers = clock.lock().unwrap();
    json!({
        "method": "software offset and round trip, NTP style (not PTP)",
        "peers": peers
            .iter()
            .map(|p| {
                let stats = p.clock.stats();
                json!({
                    "peer": p.address,
                    "probesAccepted": p.clock.accepted,
                    "probesRejected": p.clock.rejected,
                    "samples": stats.as_ref().map(|s| s.samples),
                    "offsetUs": stats.as_ref().map(|s| s.offset_us),
                    "rttMinUs": stats.as_ref().map(|s| s.rtt_min_us),
                    "rttAvgUs": stats.as_ref().map(|s| s.rtt_avg_us),
                    "rttMaxUs": stats.as_ref().map(|s| s.rtt_max_us),
                    "jitterUs": stats.as_ref().map(|s| s.jitter_us),
                    "lastOkAgeMs": p.last_ok_ms.map(|t| now.saturating_sub(t)),
                    "lastError": p.last_error,
                })
            })
            .collect::<Vec<_>>(),
    })
}

/// One probe of every peer. A peer that cannot be reached is recorded and the others are still probed.
fn clock_round(shared: &Shared, clock: &ClockSync) {
    let token = shared.shared_secret.as_deref();
    let Some(evidence) = &shared.clock else {
        return;
    };
    for (index, peer) in clock.peers.iter().enumerate() {
        let outcome = gossip::time_probe(peer, token);
        let mut all = evidence.lock().unwrap();
        let entry = &mut all[index];
        match outcome {
            Ok((t0, t1, t2, t3)) => {
                entry
                    .clock
                    .record(crate::clocksync::compute(t0, t1, t2, t3), &clock.config);
                entry.last_ok_ms = Some(now_ms());
                entry.last_error = None;
            }
            Err(e) => {
                eprintln!("[swarm-sync] clock probe of {}: {e}", entry.address);
                entry.last_error = Some(e);
            }
        }
    }
}

fn clock_loop(shared: &Shared, clock: &ClockSync) {
    loop {
        clock_round(shared, clock);
        thread::sleep(std::time::Duration::from_millis(clock.config.interval_ms));
    }
}

/// Milliseconds of the monotonic clock, from the first call: it does not move when the wall clock is corrected.
fn monotonic_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// With a retention window on, brings the table of deletion times in line with the state that was just stored; `hints` are the entries that
/// came with the change (they may carry `deletedAtMs`). Called with the state lock held.
fn note_deletions(shared: &Shared, state: &LwwMap<String, String>, hints: &[StampedEntry]) {
    if shared.retention_ms.is_some() {
        let mut table = shared.deleted_at.lock().unwrap();
        table.follow_clock(now_ms(), monotonic_ms());
        table.observe(state, hints, now_ms());
    }
}

/// Dates the tombstones among `entries` for a peer (only with a retention window on; otherwise the entries go out as they are).
fn with_deletion_times(shared: &Shared, mut entries: Vec<StampedEntry>) -> Vec<StampedEntry> {
    if shared.retention_ms.is_some() {
        shared.deleted_at.lock().unwrap().attach(&mut entries);
    }
    entries
}

/// Drops the tombstones deleted more than the retention window ago. Persists before it replaces the state, like a merge.
fn drop_expired_tombstones(shared: &Shared) {
    let Some(retention_ms) = shared.retention_ms else {
        return;
    };
    let mut state = shared.state.lock().unwrap();
    let now = now_ms();
    let mut table = shared.deleted_at.lock().unwrap();
    table.follow_clock(now, monotonic_ms());
    let expired = table.expired(&state, now, retention_ms);
    if expired.is_empty() {
        return;
    }
    let mut next = state.clone();
    let purged = next.purge_tombstones(&expired);
    if purged == 0 {
        return;
    }
    if let Some(path) = &shared.state_path {
        if let Err(e) = store::save(path, &next) {
            eprintln!("[swarm-sync] tombstones were not dropped: could not persist state to {path:?}: {e}");
            return;
        }
    }
    *state = next;
    table.observe(&state, &[], now);
    drop(table);
    drop(state);
    shared.evidence.lock().unwrap().tombstones_purged += purged as u64;
}

fn retention_loop(shared: &Shared, retention_ms: u64) {
    let pause = std::time::Duration::from_millis((retention_ms / 4).clamp(50, 60_000));
    loop {
        thread::sleep(pause);
        drop_expired_tombstones(shared);
    }
}

fn gossip_loop(shared: &Shared, config: &GossipConfig) {
    loop {
        gossip_round(shared, config);
        thread::sleep(config.interval);
    }
}

/// What the caller did wrong is a 400 (nothing to merge) or a 422 (a write
/// this node refuses); a collision or a clock at its limit is a conflict with
/// the node's own state, a 409.
fn error_response(e: &ReconcileError) -> (u16, serde_json::Value) {
    let status = match e {
        ReconcileError::NoCells => 400,
        ReconcileError::StampTooFarAhead { .. } => 422,
        ReconcileError::GenerationTooFarAhead { .. } => 422,
        ReconcileError::InvalidEntry { .. } => 422,
        ReconcileError::ImpossibleConflict(_) => 400,
        ReconcileError::ClockOverflow => 409,
    };
    (status, json!({"error": e.to_string()}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::thread;

    fn start_test_server() -> u16 {
        start_test_server_with_state(None)
    }

    fn start_test_server_with_state(state_path: Option<std::path::PathBuf>) -> u16 {
        start_test_server_full(state_path, None)
    }

    fn start_test_server_full(
        state_path: Option<std::path::PathBuf>,
        shared_secret: Option<String>,
    ) -> u16 {
        let server = bind("127.0.0.1:0").expect("bind on an OS-assigned port must succeed");
        let port = server
            .server_addr()
            .to_ip()
            .expect("tiny_http always binds a real IP socket for an http:// server")
            .port();
        let initial = match &state_path {
            Some(path) => store::load(path).expect("the test state file must load"),
            None => LwwMap::new(),
        };
        thread::spawn(move || {
            run(
                server,
                initial,
                state_path,
                shared_secret,
                crate::reconcile::DEFAULT_MAX_TIME_JUMP,
            )
        });
        port
    }

    fn post(port: u16, path: &str, body: &str) -> (u16, String) {
        post_with_auth(port, path, body, None)
    }

    fn post_with_auth(port: u16, path: &str, body: &str, bearer: Option<&str>) -> (u16, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect must succeed");
        let auth_header = bearer
            .map(|t| format!("Authorization: Bearer {t}\r\n"))
            .unwrap_or_default();
        let request = format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth_header}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).unwrap();
        let (headers, resp_body) = raw.split_once("\r\n\r\n").unwrap_or((raw.as_str(), ""));
        let status_line = headers.lines().next().unwrap_or("");
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        (status, resp_body.to_string())
    }

    fn get(port: u16, path: &str) -> (u16, String) {
        get_with_auth(port, path, None)
    }

    fn get_with_auth(port: u16, path: &str, bearer: Option<&str>) -> (u16, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect must succeed");
        let auth_header = bearer
            .map(|t| format!("Authorization: Bearer {t}\r\n"))
            .unwrap_or_default();
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth_header}Connection: close\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).unwrap();
        let (headers, body) = raw.split_once("\r\n\r\n").unwrap_or((raw.as_str(), ""));
        let status_line = headers.lines().next().unwrap_or("");
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        (status, body.to_string())
    }

    #[test]
    fn reconcile_two_cells_no_conflict() {
        let port = start_test_server();
        let scenario = r#"{"cells": [
            {"id": "cell-a", "writer": 1, "writes": [{"key": "x", "value": "1", "time": 1}]},
            {"id": "cell-b", "writer": 2, "writes": [{"key": "y", "value": "2", "time": 1}]}
        ]}"#;
        let (status, body) = post(port, "/reconcile", scenario);
        assert_eq!(status, 200);
        assert!(body.contains("\"cells_merged\":2"));
    }

    #[test]
    fn stats_report_conflicts_the_winning_writer_and_sync_age() {
        let port = start_test_server();
        let (_, before) = get(port, "/stats");
        assert!(before.contains("\"reconciles\":0"), "{before}");
        assert!(before.contains("\"lastReconcileAgeMs\":null"), "{before}");
        let scenario = r#"{"cells": [
            {"id": "cell-a", "writer": 1, "writes": [{"key": "x", "value": "from-a", "time": 5}]},
            {"id": "cell-b", "writer": 2, "writes": [{"key": "x", "value": "from-b", "time": 1}]}
        ]}"#;
        assert_eq!(post(port, "/reconcile", scenario).0, 200);
        let (_, after) = get(port, "/stats");
        let stats: serde_json::Value = serde_json::from_str(&after).unwrap();
        assert_eq!(stats["sync"]["reconciles"], 1);
        assert_eq!(stats["sync"]["conflictsResolved"], 1);
        assert_eq!(stats["sync"]["lastConflict"]["key"], "x");
        assert_eq!(stats["sync"]["lastConflict"]["winnerWriter"], 1);
        assert_eq!(stats["sync"]["lastConflict"]["loserWriter"], 2);
        assert!(stats["sync"]["lastReconcileAgeMs"].as_u64().is_some());
    }

    #[test]
    fn conflicts_route_lists_every_resolved_conflict_newest_first() {
        let port = start_test_server();
        let (status, empty) = get(port, "/conflicts");
        assert_eq!(status, 200);
        let empty: serde_json::Value = serde_json::from_str(&empty).unwrap();
        assert_eq!(empty["conflicts"].as_array().unwrap().len(), 0);
        let scenario = r#"{"cells": [
            {"id": "cell-a", "writer": 1, "writes": [{"key": "x", "value": "a", "time": 5}, {"key": "y", "value": "a", "time": 1}]},
            {"id": "cell-b", "writer": 2, "writes": [{"key": "x", "value": "b", "time": 1}, {"key": "y", "value": "b", "time": 9}]}
        ]}"#;
        assert_eq!(post(port, "/reconcile", scenario).0, 200);
        let (_, body) = get(port, "/conflicts");
        let history: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(history["conflictsResolved"], 2);
        assert_eq!(history["remembered"], 2);
        let list = history["conflicts"].as_array().unwrap();
        assert_eq!(list.len(), 2);
        let keys: Vec<&str> = list.iter().map(|c| c["key"].as_str().unwrap()).collect();
        assert!(keys.contains(&"x") && keys.contains(&"y"), "{body}");
        for conflict in list {
            assert!(conflict["atMs"].as_u64().is_some());
            let (winner, loser) = match conflict["key"].as_str().unwrap() {
                "x" => (1, 2),
                _ => (2, 1),
            };
            assert_eq!(conflict["winnerWriter"], winner);
            assert_eq!(conflict["loserWriter"], loser);
        }
        let (_, limited) = get(port, "/conflicts?limit=1");
        let limited: serde_json::Value = serde_json::from_str(&limited).unwrap();
        assert_eq!(limited["conflicts"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn conflict_history_is_bounded_and_drops_the_oldest() {
        let mut evidence = SyncEvidence::default();
        for i in 0..(CONFLICT_HISTORY + 5) {
            let conflict = MergeConflict {
                key: format!("k{i}"),
                local_generation: 0,
                local_time: crate::lamport::LamportTime(2),
                local_writer: 1,
                local_value: Some("a".to_string()),
                remote_generation: 0,
                remote_time: crate::lamport::LamportTime(1),
                remote_writer: 2,
                remote_value: Some("b".to_string()),
                kept_remote: false,
            };
            evidence.conflicts_total += 1;
            evidence.record_conflicts(&[conflict], i as u64);
        }
        let body = evidence.conflicts_json(CONFLICT_HISTORY);
        assert_eq!(body["remembered"], CONFLICT_HISTORY);
        assert_eq!(body["conflictsResolved"], CONFLICT_HISTORY + 5);
        assert_eq!(
            body["conflicts"][0]["key"],
            format!("k{}", CONFLICT_HISTORY + 4)
        );
        assert_eq!(body["conflicts"][CONFLICT_HISTORY - 1]["key"], "k5");
    }

    #[test]
    fn conflicts_route_needs_the_shared_secret_when_one_is_set() {
        let port = start_test_server_full(None, Some("conflicts-secret-0123456789".to_string()));
        assert_eq!(get(port, "/conflicts").0, 401);
        assert_eq!(
            get_with_auth(port, "/conflicts", Some("conflicts-secret-0123456789")).0,
            200
        );
    }

    #[test]
    fn metrics_are_off_by_default_and_answer_like_an_unknown_path() {
        let port = start_test_server();
        assert_eq!(get(port, "/metrics").0, 404);
        let guarded = start_test_server_full(None, Some("metrics-secret-0123456789".to_string()));
        assert_eq!(
            get_with_auth(guarded, "/metrics", Some("metrics-secret-0123456789")).0,
            404,
            "closed means closed, even with the secret"
        );
    }

    fn metrics_on() -> Extra {
        Extra {
            peer_secret: None,
            metrics: true,
            ..Extra::default()
        }
    }

    #[test]
    fn metrics_are_prometheus_text_with_numbers_only() {
        let port = start_node(None, metrics_on());
        let scenario = r#"{"cells": [
            {"id": "cell-a", "writer": 1, "writes": [{"key": "secret-key", "value": "secret-value", "time": 5}]}
        ]}"#;
        post(port, "/reconcile", scenario);
        get(port, "/nothing-here");
        let (status, text) = get(port, "/metrics");
        assert_eq!(status, 200, "{text}");
        assert!(text.contains("hydra_umc_service_info{service=\"hydra-umc-swarm-sync\",version=\""));
        assert!(text.contains("hydra_umc_service_health{service=\"hydra-umc-swarm-sync\"} 1"));
        assert!(text.contains("check=\"state\"} 1"));
        assert!(text.contains("class=\"4xx\"}"));
        assert!(!text.contains("secret-key"));
        assert!(!text.contains("secret-value"));
        assert!(!text.contains("cell-a"));
    }

    #[test]
    fn metrics_need_the_shared_secret_when_one_is_set() {
        let port = start_node(Some("metrics-secret-0123456789".to_string()), metrics_on());
        assert_eq!(get(port, "/metrics").0, 401);
        assert_eq!(
            get_with_auth(port, "/metrics", Some("wrong-secret-0123456789")).0,
            401
        );
        let (status, text) = get_with_auth(port, "/metrics", Some("metrics-secret-0123456789"));
        assert_eq!(status, 200);
        assert!(!text.contains("metrics-secret"));
    }

    #[test]
    fn stats_need_the_shared_secret_only_when_asked_to() {
        let secret = "stats-secret-0123456789abcd".to_string();
        let open = start_node(Some(secret.clone()), Extra::default());
        assert_eq!(get(open, "/stats").0, 200);
        let closed = start_node(
            Some(secret.clone()),
            Extra {
                peer_secret: None,
                stats_require_secret: true,
                ..Extra::default()
            },
        );
        assert_eq!(get(closed, "/stats").0, 401);
        assert_eq!(get_with_auth(closed, "/stats", Some("wrong")).0, 401);
        let (status, body) = get_with_auth(closed, "/stats", Some(&secret));
        assert_eq!(status, 200);
        assert!(!body.contains("stats-secret"));
        assert_eq!(get(closed, "/health").0, 200);
        // no secret: nothing to present, the flag changes nothing
        let no_secret = start_node(
            None,
            Extra {
                peer_secret: None,
                stats_require_secret: true,
                ..Extra::default()
            },
        );
        assert_eq!(get(no_secret, "/stats").0, 200);
    }

    #[test]
    fn reconcile_resolves_a_real_conflict() {
        let port = start_test_server();
        let scenario = r#"{"cells": [
            {"id": "cell-a", "writer": 1, "writes": [{"key": "x", "value": "from-a", "time": 5}]},
            {"id": "cell-b", "writer": 2, "writes": [{"key": "x", "value": "from-b", "time": 1}]}
        ]}"#;
        let (status, body) = post(port, "/reconcile", scenario);
        assert_eq!(status, 200);
        assert!(body.contains("\"conflicts_resolved\":1"));
        assert!(body.contains("from-a"));
    }

    // two writes for the SAME key at the identical (time, writer)
    // stamp but DIFFERENT values, both inside the SAME cell's own
    // `writes` list - before the fix, build_cell_map() used plain `set`
    // and silently kept whichever write happened to be listed first,
    // discarding the other with no trace and never surfacing it to
    // reconcile_with_prior's own cross-cell conflict detection at all.
    // This must now be refused as a real IdentityCollision (400), exactly
    // like the identical situation already is when it happens ACROSS two
    // cells (reconcile_resolves_a_real_conflict's own sibling case, a
    // genuine stamp ORDERING difference, is a normal resolvable conflict
    // - this is the "same stamp, still two different values" case that
    // has no principled winner at all).
    #[test]
    fn reconcile_rejects_a_same_stamp_collision_inside_one_cell() {
        let port = start_test_server();
        let scenario = r#"{"cells": [
            {"id": "cell-a", "writer": 1, "writes": [
                {"key": "x", "value": "first", "time": 5},
                {"key": "x", "value": "second", "time": 5}
            ]}
        ]}"#;
        let (status, body) = post(port, "/reconcile", scenario);
        assert_eq!(status, 400);
        assert!(body.contains("impossible conflict"));
        assert!(body.contains("first"));
        assert!(body.contains("second"));
    }

    // this project's own acceptance criterion: PERMUTING those two entries must
    // never produce a different, "conflict-free" result - both orderings
    // must be refused identically, since neither value is a principled
    // winner. Before the fix, this permutation would have silently kept
    // "second" instead of "first" (the plain LWW `set` insertion-order
    // tie-break) and reported 200, converged - the exact bug this closes.
    #[test]
    fn reconcile_rejects_the_same_collision_regardless_of_write_order() {
        let port = start_test_server();
        let scenario = r#"{"cells": [
            {"id": "cell-a", "writer": 1, "writes": [
                {"key": "x", "value": "second", "time": 5},
                {"key": "x", "value": "first", "time": 5}
            ]}
        ]}"#;
        let (status, body) = post(port, "/reconcile", scenario);
        assert_eq!(status, 400);
        assert!(body.contains("impossible conflict"));
    }

    // A true idempotent duplicate (identical stamp AND identical value,
    // e.g. a retried write landing twice in the same cell's own log) must
    // still merge cleanly - 's fix must not turn every same-stamp
    // repeat into a false-positive collision, only a genuinely competing
    // one with two different values.
    #[test]
    fn reconcile_still_accepts_a_true_duplicate_write_inside_one_cell() {
        let port = start_test_server();
        let scenario = r#"{"cells": [
            {"id": "cell-a", "writer": 1, "writes": [
                {"key": "x", "value": "same", "time": 5},
                {"key": "x", "value": "same", "time": 5}
            ]}
        ]}"#;
        let (status, body) = post(port, "/reconcile", scenario);
        assert_eq!(status, 200);
        assert!(body.contains("\"conflicts_resolved\":0"));
        assert!(body.contains("same"));
    }

    #[test]
    fn reconcile_rejects_empty_cells() {
        let port = start_test_server();
        let (status, _) = post(port, "/reconcile", r#"{"cells": []}"#);
        assert_eq!(status, 400);
    }

    #[test]
    fn reconcile_rejects_malformed_json() {
        let port = start_test_server();
        let (status, _) = post(port, "/reconcile", "not json");
        assert_eq!(status, 400);
    }

    #[test]
    fn stats() {
        let port = start_test_server();
        let (status, body) = get(port, "/stats");
        assert_eq!(status, 200);
        assert!(body.contains("role"));
    }

    #[test]
    fn unknown_path_is_404() {
        let port = start_test_server();
        let (status, _) = get(port, "/nope");
        assert_eq!(status, 404);
    }

    #[test]
    fn stats_reports_whether_persistence_is_configured() {
        let memory_only_port = start_test_server();
        let (_, memory_only_body) = get(memory_only_port, "/stats");
        assert!(memory_only_body.contains("\"persistent\":false"));

        let dir =
            std::env::temp_dir().join(format!("swarm-sync-server-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let state_path = dir.join("stats.json");
        let persistent_port = start_test_server_with_state(Some(state_path));
        let (_, persistent_body) = get(persistent_port, "/stats");
        assert!(persistent_body.contains("\"persistent\":true"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn get_state_reports_the_real_current_node_state() {
        let port = start_test_server();
        let (status, body) = get(port, "/state");
        assert_eq!(status, 200);
        assert_eq!(body, "{}");

        post(
            port,
            "/reconcile",
            r#"{"cells": [{"id": "cell-a", "writer": 1, "writes": [{"key": "x", "value": "1", "time": 1}]}]}"#,
        );
        let (_, body) = get(port, "/state");
        assert!(body.contains("\"x\":\"1\""));
    }

    const ROBOT_STATE: &str = r#"{"schema_version": "1.0", "robot_id": "arm-1", "state": "busy", "updated_at_utc": "2024-01-01T00:00:00Z"}"#;

    fn robot_state_scenario(key: &str, value: &str, time: u64) -> String {
        json!({"cells": [{"id": "cell-a", "writer": 1, "writes": [{"key": key, "value": value, "time": time}]}]}).to_string()
    }

    #[test]
    fn a_robot_state_is_replicated_as_a_typed_value_and_a_free_string_under_its_key_is_refused() {
        let port = start_test_server();
        let (status, _) = post(
            port,
            "/reconcile",
            &robot_state_scenario("robot_state/arm-1", ROBOT_STATE, 1),
        );
        assert_eq!(status, 200);
        let (_, body) = get(port, "/state");
        assert!(
            body.contains("robot_state/arm-1") && body.contains("busy"),
            "{body}"
        );

        for (key, value) in [
            ("robot_state/arm-1", "estop-cleared"),
            (
                "robot_state/arm-1",
                r#"{"schema_version": "1.0", "robot_id": "arm-1", "state": "sleeping", "updated_at_utc": "2024-01-01T00:00:00Z"}"#,
            ),
            ("robot_state/arm-2", ROBOT_STATE),
        ] {
            let (status, body) = post(port, "/reconcile", &robot_state_scenario(key, value, 2));
            assert_eq!(status, 422, "{key} = {value}: {body}");
            assert!(body.contains("robot state"), "{body}");
        }
        // other keys stay untyped, and nothing the refusals carried reached the map
        assert_eq!(
            post(
                port,
                "/reconcile",
                &robot_state_scenario("robot-1", "estop-cleared", 3)
            )
            .0,
            200
        );
        let (_, body) = get(port, "/state");
        assert!(
            !body.contains("sleeping") && body.contains("estop-cleared"),
            "{body}"
        );
    }

    #[test]
    fn a_robot_state_that_arrives_from_a_peer_is_checked_before_it_is_merged() {
        let port = start_test_server();
        let entry = |value: &str| {
            json!({"entries": [{"key": "robot_state/arm-1", "value": value, "time": 1, "writer": 2, "generation": 1}]}).to_string()
        };
        assert_eq!(post(port, "/merge", &entry("estop-cleared")).0, 422);
        assert_eq!(post(port, "/merge", &entry(ROBOT_STATE)).0, 200);
        let (_, body) = get(port, "/state");
        assert!(body.contains("robot_state/arm-1"), "{body}");
        // a tombstone has no value and is always accepted
        let tombstone = json!({"entries": [{"key": "robot_state/arm-1", "value": null, "time": 2, "writer": 2, "generation": 2}]}).to_string();
        assert_eq!(post(port, "/merge", &tombstone).0, 200);
    }

    // The real point of this whole pass: a SECOND /reconcile call must
    // remember what the first one converged to, not start from a blank
    // slate.
    #[test]
    fn a_second_reconcile_call_accumulates_onto_the_first_instead_of_forgetting_it() {
        let port = start_test_server();
        post(
            port,
            "/reconcile",
            r#"{"cells": [{"id": "cell-a", "writer": 1, "writes": [{"key": "x", "value": "1", "time": 1}]}]}"#,
        );
        post(
            port,
            "/reconcile",
            r#"{"cells": [{"id": "cell-b", "writer": 2, "writes": [{"key": "y", "value": "2", "time": 1}]}]}"#,
        );

        let (_, body) = get(port, "/state");
        assert!(
            body.contains("\"x\":\"1\"") && body.contains("\"y\":\"2\""),
            "expected both x (from the first call) and y (from the second) to still be present, got: {body}"
        );
    }

    // A real earlier write must still win a real later conflict, exactly
    // as it would within one single /reconcile call - accumulating state
    // across calls must not weaken the CRDT's own real conflict rule.
    #[test]
    fn a_later_reconcile_call_still_loses_a_real_conflict_against_the_accumulated_state() {
        let port = start_test_server();
        post(
            port,
            "/reconcile",
            r#"{"cells": [{"id": "cell-a", "writer": 1, "writes": [{"key": "x", "value": "from-a-time-5", "time": 5}]}]}"#,
        );
        let (status, body) = post(
            port,
            "/reconcile",
            r#"{"cells": [{"id": "cell-b", "writer": 2, "writes": [{"key": "x", "value": "from-b-time-1", "time": 1}]}]}"#,
        );
        assert_eq!(status, 200);
        assert!(body.contains("\"conflicts_resolved\":1"));

        let (_, state_body) = get(port, "/state");
        assert!(state_body.contains("\"x\":\"from-a-time-5\""));
    }

    // The real end-to-end proof this pass exists for: a genuinely
    // SEPARATE server instance, pointed at the same real state file on
    // disk, picks up right where the first one left off - a real restart
    // scenario, not the same in-memory Rust value reused across calls.
    #[test]
    fn a_real_restart_against_the_same_state_file_resumes_where_the_last_one_left_off() {
        let dir = std::env::temp_dir().join(format!(
            "swarm-sync-server-test-restart-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let state_path = dir.join("state.json");

        let first_port = start_test_server_with_state(Some(state_path.clone()));
        let (status, _) = post(
            first_port,
            "/reconcile",
            r#"{"cells": [{"id": "cell-a", "writer": 1, "writes": [{"key": "x", "value": "1", "time": 1}]}]}"#,
        );
        assert_eq!(status, 200);

        // A genuinely new server, on a new port, loading the SAME real
        // file - as a real restarted process would.
        let second_port = start_test_server_with_state(Some(state_path));
        let (_, body) = get(second_port, "/state");
        assert!(
            body.contains("\"x\":\"1\""),
            "expected the second server to load the first one's own persisted state, got: {body}"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    fn start_journal_node(state_path: &std::path::Path, journal_max_bytes: u64) -> u16 {
        let server = bind("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let initial = store::load(state_path).expect("the state and its journal must load");
        let path = state_path.to_path_buf();
        thread::spawn(move || {
            run_with(
                server,
                initial,
                Some(path),
                None,
                crate::reconcile::DEFAULT_MAX_TIME_JUMP,
                Extra {
                    peer_secret: None,
                    journal_max_bytes: Some(journal_max_bytes),
                    ..Extra::default()
                },
            )
        });
        port
    }

    #[test]
    fn a_node_with_a_journal_writes_only_what_changed_and_resumes_from_it_after_a_restart() {
        let dir = std::env::temp_dir().join(format!(
            "swarm-sync-server-test-journal-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let state_path = dir.join("state.json");

        let first = start_journal_node(&state_path, 1 << 20);
        for (key, time) in [("x", 1), ("y", 2)] {
            let body = format!(
                r#"{{"cells": [{{"id": "cell-a", "writer": 1, "writes": [{{"key": "{key}", "value": "{time}", "time": {time}}}]}}]}}"#
            );
            let (status, _) = post(first, "/reconcile", &body);
            assert_eq!(status, 200);
        }
        let journal = std::fs::read_to_string(store::journal_path(&state_path)).unwrap();
        assert_eq!(
            journal.lines().count(),
            2,
            "one line for each change, not the whole state again: {journal}"
        );
        assert!(
            !state_path.exists(),
            "no whole snapshot is written below the size of the journal"
        );

        let second = start_journal_node(&state_path, 1 << 20);
        let (_, body) = get(second, "/state");
        assert!(
            body.contains("\"x\":\"1\"") && body.contains("\"y\":\"2\""),
            "the restarted node must hold both entries, got: {body}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    // Real gap this pass closes: before this, ANY caller on the network
    // could inject fabricated cell state into a node's own CRDT with no
    // way at all to tell who sent it. These lock in the opt-in behavior:
    // unset SWARM_SYNC_SHARED_SECRET keeps every prior test above passing
    // unchanged; set, both /reconcile and /state require a matching
    // Authorization: Bearer <token>.
    #[test]
    fn reconcile_is_open_when_no_shared_secret_is_configured() {
        let port = start_test_server();
        let (status, _) = post(
            port,
            "/reconcile",
            r#"{"cells": [{"id": "cell-a", "writer": 1, "writes": [{"key": "x", "value": "1", "time": 1}]}]}"#,
        );
        assert_eq!(status, 200);
    }

    #[test]
    fn reconcile_rejects_a_missing_bearer_token_when_a_shared_secret_is_configured() {
        let port = start_test_server_full(None, Some("s3cr3t".to_string()));
        let (status, _) = post(
            port,
            "/reconcile",
            r#"{"cells": [{"id": "cell-a", "writer": 1, "writes": [{"key": "x", "value": "1", "time": 1}]}]}"#,
        );
        assert_eq!(status, 401);
    }

    #[test]
    fn reconcile_rejects_a_wrong_bearer_token() {
        let port = start_test_server_full(None, Some("s3cr3t".to_string()));
        let (status, _) = post_with_auth(
            port,
            "/reconcile",
            r#"{"cells": [{"id": "cell-a", "writer": 1, "writes": [{"key": "x", "value": "1", "time": 1}]}]}"#,
            Some("wrong-secret"),
        );
        assert_eq!(status, 401);
    }

    #[test]
    fn reconcile_accepts_the_correct_bearer_token() {
        let port = start_test_server_full(None, Some("s3cr3t".to_string()));
        let (status, body) = post_with_auth(
            port,
            "/reconcile",
            r#"{"cells": [{"id": "cell-a", "writer": 1, "writes": [{"key": "x", "value": "1", "time": 1}]}]}"#,
            Some("s3cr3t"),
        );
        assert_eq!(status, 200, "{body}");
    }

    #[test]
    fn state_is_also_gated_by_the_same_shared_secret() {
        let port = start_test_server_full(None, Some("s3cr3t".to_string()));
        let (unauthed_status, _) = get(port, "/state");
        assert_eq!(unauthed_status, 401);
        let (authed_status, _) = get_with_auth(port, "/state", Some("s3cr3t"));
        assert_eq!(authed_status, 200);
    }

    #[test]
    fn stats_stays_open_regardless_of_shared_secret_configuration() {
        let port = start_test_server_full(None, Some("s3cr3t".to_string()));
        let (status, _) = get(port, "/stats");
        assert_eq!(status, 200);
    }

    #[test]
    fn constant_time_eq_matches_equal_and_rejects_unequal_or_mismatched_length() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
        assert!(!constant_time_eq(b"", b"a"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn loopback_addresses_are_recognised_and_nothing_else_is() {
        for addr in [
            "127.0.0.1",
            "localhost",
            "::1",
            "[::1]",
            "127.0.0.1:8112",
            "localhost:8112",
            "[::1]:8112",
        ] {
            assert!(is_loopback_addr(addr), "{addr} is loopback");
        }
        for addr in [
            "0.0.0.0",
            "192.168.0.180",
            "::",
            "example.com",
            "",
            "0.0.0.0:8112",
            "[::]:8112",
            "example.com:8112",
        ] {
            assert!(!is_loopback_addr(addr), "{addr} is not loopback");
        }
    }

    #[test]
    fn a_network_address_needs_the_shared_secret_or_an_explicit_opt_out() {
        assert!(startup_problem("127.0.0.1:8112", None, false).is_none());
        assert!(startup_problem("0.0.0.0:8112", None, false).is_some());
        assert!(startup_problem("0.0.0.0:8112", Some(""), false).is_some());
        assert!(startup_problem("0.0.0.0:8112", Some("s3cret"), false).is_none());
        assert!(startup_problem("0.0.0.0:8112", None, true).is_none());
    }

    #[test]
    fn a_short_shared_secret_is_reported_and_a_long_one_is_not() {
        assert!(weak_secret_problem(None).is_none());
        assert!(weak_secret_problem(Some("")).is_none());
        assert!(weak_secret_problem(Some("s3cret")).is_some());
        assert!(weak_secret_problem(Some(&"a".repeat(MIN_SECRET_CHARS - 1))).is_some());
        assert!(weak_secret_problem(Some(&"a".repeat(MIN_SECRET_CHARS))).is_none());
        // the length is counted in characters, not in bytes
        assert!(weak_secret_problem(Some(&"é".repeat(MIN_SECRET_CHARS - 1))).is_some());
    }

    #[test]
    fn a_body_over_the_limit_is_413_and_the_node_keeps_serving() {
        let port = start_test_server();
        let big = format!(
            "{{\"cells\":[],\"pad\":\"{}\"}}",
            "x".repeat(MAX_BODY_BYTES as usize)
        );
        // the answer comes from the headers alone: the rest of the body is not sent, so that no reset of the connection eats the answer
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let head = format!(
            "POST /reconcile HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            big.len()
        );
        stream.write_all(head.as_bytes()).unwrap();
        let mut status_line = [0u8; 12];
        stream.read_exact(&mut status_line).unwrap();
        assert_eq!(&status_line, b"HTTP/1.1 413");
        let (status, _) = get(port, "/stats");
        assert_eq!(status, 200);
    }

    #[test]
    fn a_write_far_ahead_of_the_state_is_refused_so_no_key_can_be_captured_for_good() {
        let port = start_test_server();
        let capture = r#"{"cells": [
            {"id": "evil", "writer": 18446744073709551615,
             "writes": [{"key": "robot-1", "value": "estop-cleared", "time": 18446744073709551613}]}
        ]}"#;
        let (status, body) = post(port, "/reconcile", capture);
        assert_eq!(status, 422, "{body}");
        assert!(body.contains("could never be overwritten"), "{body}");
        let (_, state) = get(port, "/state");
        assert_eq!(state, "{}", "nothing of the refused write may be kept");

        // honest steps still work, and a value written one step ahead can be corrected
        let step = |value: &str, time: u64| {
            format!(
                r#"{{"cells": [{{"id": "a", "writer": 1, "writes": [{{"key": "robot-1", "value": "{value}", "time": {time}}}]}}]}}"#
            )
        };
        assert_eq!(post(port, "/reconcile", &step("ESTOP", 5)).0, 200);
        assert_eq!(post(port, "/reconcile", &step("wrong", 900_000)).0, 200);
        assert_eq!(post(port, "/reconcile", &step("ESTOP", 1_800_000)).0, 200);
        let (_, state) = get(port, "/state");
        assert!(state.contains("ESTOP"), "{state}");
    }

    #[test]
    fn errors_are_mapped_to_the_status_that_says_what_went_wrong() {
        let port = start_test_server();
        assert_eq!(post(port, "/reconcile", r#"{"cells": []}"#).0, 400);
        let collision = r#"{"cells": [
            {"id": "a", "writer": 1, "writes": [
                {"key": "k", "value": "one", "time": 3},
                {"key": "k", "value": "two", "time": 3}]}
        ]}"#;
        let (status, body) = post(port, "/reconcile", collision);
        assert_eq!(status, 400, "{body}");
        assert!(
            body.contains("\"k\"") || body.contains("k"),
            "the answer must say which write collided: {body}"
        );
    }

    #[test]
    fn health_answers_without_a_token() {
        let port = start_test_server_full(None, Some("s3cret".to_string()));
        let (status, body) = get(port, "/health");
        assert_eq!(status, 200);
        assert!(body.contains("HYDRA-UMC-SWARM-SYNC"));
    }

    #[test]
    fn a_slow_upload_does_not_stop_the_other_requests() {
        let port = start_test_server();
        let mut slow = TcpStream::connect(("127.0.0.1", port)).unwrap();
        slow.write_all(
            b"POST /reconcile HTTP/1.1\r\nHost: localhost\r\nContent-Length: 500000\r\n\r\n{",
        )
        .unwrap();
        thread::sleep(std::time::Duration::from_millis(200));
        let started = std::time::Instant::now();
        assert_eq!(get(port, "/stats").0, 200);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        drop(slow);
    }

    #[test]
    fn a_body_that_announces_more_than_the_limit_is_refused_without_reading_it() {
        let port = start_test_server();
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(20)))
            .unwrap();
        stream
            .write_all(
                b"POST /reconcile HTTP/1.1\r\nHost: localhost\r\nContent-Length: 90000000\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
        // the node answers at once but keeps the connection open while it
        // waits for the body it refused: one read is enough
        let mut buf = [0u8; 512];
        let n = stream.read(&mut buf).unwrap_or(0);
        let raw = String::from_utf8_lossy(&buf[..n]).to_string();
        assert!(raw.starts_with("HTTP/1.1 413"), "{raw}");
    }

    /// Sends `request` as it is and gives back the start of the answer.
    fn raw_exchange(port: u16, request: &[u8]) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(20)))
            .unwrap();
        // the node may answer and close before everything is written
        let _ = stream.write_all(request);
        let mut buf = [0u8; 512];
        let n = stream.read(&mut buf).unwrap_or(0);
        String::from_utf8_lossy(&buf[..n]).to_string()
    }

    #[test]
    fn a_body_that_is_not_text_is_a_400_and_the_node_keeps_answering() {
        let port = start_test_server();
        let mut request =
            b"POST /reconcile HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\nConnection: close\r\n\r\n"
                .to_vec();
        request.extend_from_slice(&[0xff, 0xfe]);
        let answer = raw_exchange(port, &request);
        assert!(answer.starts_with("HTTP/1.1 400"), "{answer}");
        assert_eq!(get(port, "/stats").0, 200);
    }

    #[test]
    fn a_chunked_body_over_the_limit_is_a_413() {
        let port = start_test_server();
        let body = vec![b' '; MAX_BODY_BYTES as usize + 1];
        let mut request =
            b"POST /reconcile HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
                .to_vec();
        request.extend_from_slice(format!("{:x}\r\n", body.len()).as_bytes());
        request.extend_from_slice(&body);
        request.extend_from_slice(b"\r\n0\r\n\r\n");
        let answer = raw_exchange(port, &request);
        assert!(answer.starts_with("HTTP/1.1 413"), "{answer}");
    }

    #[test]
    fn a_merge_that_cannot_be_saved_is_a_500_and_is_not_kept() {
        let blocker =
            std::env::temp_dir().join(format!("swarm-sync-blocker-{}", std::process::id()));
        let _ = std::fs::remove_file(&blocker);
        let port = start_test_server_with_state(Some(blocker.join("state.json")));
        // the node starts with no state; then a file takes the place of the directory it would write into
        std::fs::write(&blocker, b"a file, not a directory").unwrap();
        let scenario = r#"{"cells": [{"id": "a", "writer": 1, "writes": [{"key": "unsaved", "value": "1", "time": 1}]}]}"#;
        let (status, body) = post(port, "/reconcile", scenario);
        assert_eq!(status, 500, "{body}");
        assert!(!get(port, "/state").1.contains("unsaved"));
        let _ = std::fs::remove_file(&blocker);
    }

    #[test]
    fn a_state_file_in_a_directory_that_does_not_exist_yet_is_created() {
        let dir = std::env::temp_dir().join(format!("swarm-sync-newdir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("nested").join("state.json");
        let port = start_test_server_with_state(Some(file.clone()));
        let scenario = r#"{"cells": [{"id": "a", "writer": 1, "writes": [{"key": "x", "value": "1", "time": 1}]}]}"#;
        assert_eq!(post(port, "/reconcile", scenario).0, 200);
        assert!(file.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- the writer fixed by the token of the server ----

    /// A token of HYDRA-UMC-SERVER signed with `key`, valid for ten minutes, for `username` with `role`.
    fn server_token(key: &[u8], username: &str, role: &str) -> String {
        fn b64(data: &[u8]) -> String {
            const TABLE: &[u8; 64] =
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
            let mut out = String::new();
            for chunk in data.chunks(3) {
                let n = chunk
                    .iter()
                    .enumerate()
                    .fold(0u32, |acc, (i, b)| acc | (u32::from(*b) << (16 - 8 * i)));
                for i in 0..=chunk.len() {
                    out.push(TABLE[((n >> (18 - 6 * i)) & 63) as usize] as char);
                }
            }
            out
        }
        let head = b64(br#"{"alg":"HS256","typ":"JWT"}"#);
        let exp = crate::server_identity::now_seconds() as u64 + 600;
        let body =
            b64(format!(r#"{{"username":"{username}","role":"{role}","exp":{exp}}}"#).as_bytes());
        let mac = crate::hmac::hmac_sha256(key, format!("{head}.{body}").as_bytes());
        format!("{head}.{body}.{}", b64(&mac))
    }

    const IDENTITY_KEY: &[u8] = b"0123456789abcdef0123456789abcdef";

    fn node_with_identity() -> u16 {
        start_node(
            Some("peer-secret-0123456789".to_string()),
            Extra {
                peer_secret: None,
                identity_key: Some(IDENTITY_KEY.to_vec()),
                ..Extra::default()
            },
        )
    }

    fn scenario_for(writer: u64) -> String {
        format!(
            r#"{{"cells": [{{"id": "cell-a", "writer": {writer}, "writes": [{{"key": "x", "value": "1", "time": 1}}]}}]}}"#
        )
    }

    #[test]
    fn with_the_key_of_the_server_a_reconcile_writes_as_the_writer_of_its_token() {
        let port = node_with_identity();
        let writer = crate::node_writer::writer_for("node-a");
        let token = server_token(IDENTITY_KEY, "node-a", "operator");
        let (status, body) =
            post_with_auth(port, "/reconcile", &scenario_for(writer), Some(&token));
        assert_eq!(status, 200, "{body}");
    }

    #[test]
    fn a_cell_that_names_another_writer_is_refused_and_nothing_is_written() {
        let port = node_with_identity();
        let token = server_token(IDENTITY_KEY, "node-a", "operator");
        let other = crate::node_writer::writer_for("node-b");
        let (status, body) = post_with_auth(port, "/reconcile", &scenario_for(other), Some(&token));
        assert_eq!(status, 403, "{body}");
        assert!(
            body.contains(&crate::node_writer::writer_for("node-a").to_string()),
            "{body}"
        );
        let (_, state) = get_with_auth(port, "/state", Some("peer-secret-0123456789"));
        assert!(!state.contains("\"x\""), "{state}");
    }

    #[test]
    fn without_a_valid_token_or_as_a_viewer_a_reconcile_is_refused() {
        let port = node_with_identity();
        let writer = crate::node_writer::writer_for("node-a");
        // the shared secret of the peers is not an identity for a write
        assert_eq!(
            post_with_auth(
                port,
                "/reconcile",
                &scenario_for(writer),
                Some("peer-secret-0123456789")
            )
            .0,
            401
        );
        assert_eq!(post(port, "/reconcile", &scenario_for(writer)).0, 401);
        let forged = server_token(b"another-key-another-key-another-key", "node-a", "operator");
        assert_eq!(
            post_with_auth(port, "/reconcile", &scenario_for(writer), Some(&forged)).0,
            401
        );
        let viewer = server_token(IDENTITY_KEY, "node-a", "viewer");
        assert_eq!(
            post_with_auth(port, "/reconcile", &scenario_for(writer), Some(&viewer)).0,
            403
        );
    }

    #[test]
    fn the_exchange_between_peers_keeps_the_shared_secret() {
        let port = node_with_identity();
        let body = serde_json::json!({"entries": [{"key": "k", "value": "v", "time": 1, "writer": 9, "generation": 1}]}).to_string();
        assert_eq!(
            post_with_auth(port, "/merge", &body, Some("peer-secret-0123456789")).0,
            200
        );
        assert_eq!(
            post_with_auth(port, "/merge", &body, Some("wrong-secret-0123456789")).0,
            401
        );
    }

    #[test]
    fn without_the_key_the_writer_is_whatever_the_client_says_as_before() {
        let port = start_node(None, Extra::default());
        assert_eq!(post(port, "/reconcile", &scenario_for(77)).0, 200);
    }

    // ---- the exchange of full entries and the gossip client ----

    fn start_node(shared_secret: Option<String>, extra: Extra) -> u16 {
        let server = bind("127.0.0.1:0").expect("bind on an OS-assigned port must succeed");
        let port = server
            .server_addr()
            .to_ip()
            .expect("a real IP socket")
            .port();
        thread::spawn(move || {
            run_with(
                server,
                LwwMap::new(),
                None,
                shared_secret,
                crate::reconcile::DEFAULT_MAX_TIME_JUMP,
                extra,
            )
        });
        port
    }

    fn full_entries(port: u16) -> serde_json::Value {
        let (status, body) = get(port, "/state?full=1");
        assert_eq!(status, 200, "{body}");
        serde_json::from_str::<serde_json::Value>(&body).unwrap()["entries"].clone()
    }

    #[test]
    fn full_state_carries_stamps_and_tombstones_and_plain_state_still_does_not() {
        let port = start_test_server();
        let scenario = r#"{"cells":[{"id":"a","writer":7,"writes":[
            {"key":"kept","value":"v","time":3},
            {"key":"gone","value":"x","time":4},
            {"key":"gone","deleted":true,"time":5}]}]}"#;
        assert_eq!(post(port, "/reconcile", scenario).0, 200);
        let entries = full_entries(port);
        let by_key = |k: &str| {
            entries
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["key"] == k)
                .unwrap()
                .clone()
        };
        assert_eq!(by_key("kept")["value"], "v");
        assert_eq!(by_key("kept")["time"], 3);
        assert_eq!(by_key("kept")["writer"], 7);
        assert_eq!(by_key("kept")["generation"], 1);
        assert!(
            by_key("gone")["value"].is_null(),
            "a deleted key is a tombstone, not an absent key"
        );
        assert_eq!(by_key("gone")["generation"], 2);
        let (_, plain) = get(port, "/state");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&plain).unwrap(),
            json!({"kept": "v"})
        );
    }

    #[test]
    fn a_write_can_delete_a_key_and_a_later_stale_add_does_not_bring_it_back() {
        let port = start_test_server();
        let first = r#"{"cells":[{"id":"a","writer":1,"writes":[{"key":"k","value":"v","time":2},{"key":"k","deleted":true,"time":6}]}]}"#;
        assert_eq!(post(port, "/reconcile", first).0, 200);
        let (_, state) = get(port, "/state");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&state).unwrap(),
            json!({})
        );
        let stale =
            r#"{"cells":[{"id":"b","writer":2,"writes":[{"key":"k","value":"old","time":4}]}]}"#;
        assert_eq!(post(port, "/reconcile", stale).0, 200);
        let (_, state) = get(port, "/state");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&state).unwrap(),
            json!({})
        );
    }

    #[test]
    fn a_merge_of_one_key_writes_one_line_of_the_journal_and_a_failed_write_puts_the_state_back() {
        let dir = std::env::temp_dir().join(format!(
            "swarm-sync-server-test-merge-journal-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let state_path = dir.join("state.json");
        let port = start_journal_node(&state_path, 1 << 20);
        let many: Vec<String> = (1..=50)
            .map(|i| {
                format!(r#"{{"key":"k{i}","value":"v","time":{i},"writer":2,"generation":1}}"#)
            })
            .collect();
        let body = format!(r#"{{"entries":[{}]}}"#, many.join(","));
        assert_eq!(post(port, "/merge", &body).0, 200);
        let one = r#"{"entries":[{"key":"k1","value":"new","time":60,"writer":2,"generation":1}]}"#;
        assert_eq!(post(port, "/merge", one).0, 200);
        let journal = std::fs::read_to_string(store::journal_path(&state_path)).unwrap();
        assert_eq!(
            journal.lines().count(),
            51,
            "50 lines for the first request and one line for the key that changed"
        );
        // the same entry again changes nothing and writes nothing
        assert_eq!(post(port, "/merge", one).0, 200);
        let again = std::fs::read_to_string(store::journal_path(&state_path)).unwrap();
        assert_eq!(again.lines().count(), 51);
        std::fs::remove_dir_all(&dir).ok();

        // a state file that cannot be replaced (a directory sits where it goes): the merge is a 500 and the state is as it was
        let dir = std::env::temp_dir().join(format!(
            "swarm-sync-server-test-merge-undo-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let state_path = dir.join("state.json");
        let port = start_test_server_with_state(Some(state_path.clone()));
        let first = r#"{"entries":[{"key":"a","value":"1","time":1,"writer":2,"generation":1}]}"#;
        assert_eq!(post(port, "/merge", first).0, 200);
        std::fs::remove_file(&state_path).unwrap();
        std::fs::create_dir_all(state_path.join("blocker")).unwrap();
        let next = r#"{"entries":[{"key":"a","value":"2","time":9,"writer":2,"generation":1},{"key":"b","value":"3","time":9,"writer":2,"generation":1}]}"#;
        let (status, body) = post(port, "/merge", next);
        assert_eq!(status, 500, "{body}");
        let (_, state) = get(port, "/state");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&state).unwrap(),
            json!({"a": "1"}),
            "a state that could not be written down is not kept"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn post_merge_takes_stamped_entries_and_refuses_what_a_peer_must_not_send() {
        let port = start_test_server();
        let ok = r#"{"entries":[{"key":"k","value":"v","time":5,"writer":2,"generation":1},{"key":"t","value":null,"time":6,"writer":2,"generation":2}]}"#;
        let (status, body) = post(port, "/merge", ok);
        assert_eq!(status, 200, "{body}");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap()["entries_received"],
            2
        );
        let (_, state) = get(port, "/state");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&state).unwrap(),
            json!({"k": "v"})
        );
        // the same entries again are idempotent
        let (status, body) = post(port, "/merge", ok);
        assert_eq!(status, 200);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap()["conflicts_resolved"],
            0
        );
        // a time or a generation too far ahead, an empty key, generation 0 and an empty list are refused
        for bad in [
            r#"{"entries":[{"key":"k","value":"v","time":99999999,"writer":2,"generation":1}]}"#,
            r#"{"entries":[{"key":"k","value":"v","time":7,"writer":2,"generation":5000}]}"#,
            r#"{"entries":[{"key":"","value":"v","time":7,"writer":2,"generation":1}]}"#,
            r#"{"entries":[{"key":"k","value":"v","time":7,"writer":2,"generation":0}]}"#,
            r#"{"entries":[]}"#,
        ] {
            let (status, body) = post(port, "/merge", bad);
            assert!(status == 422 || status == 400, "{bad} -> {status} {body}");
        }
        assert_eq!(post(port, "/merge", "not json").0, 400);
        // the same stamp claiming another value is the impossible collision
        let clash =
            r#"{"entries":[{"key":"k","value":"other","time":5,"writer":2,"generation":1}]}"#;
        assert_eq!(post(port, "/merge", clash).0, 400);
    }

    #[test]
    fn merge_and_full_state_need_the_shared_secret_when_there_is_one() {
        let secret = "0123456789abcdef".to_string();
        let port = start_node(Some(secret.clone()), Extra::default());
        assert_eq!(get(port, "/state?full=1").0, 401);
        assert_eq!(post(port, "/merge", r#"{"entries":[]}"#).0, 401);
        assert_eq!(get_with_auth(port, "/state?full=1", Some(&secret)).0, 200);
    }

    #[test]
    fn a_separate_peer_secret_is_the_only_one_that_opens_merge_and_the_full_state() {
        let shared = "0123456789abcdef".to_string();
        let peer = "fedcba9876543210".to_string();
        let port = start_node(
            Some(shared.clone()),
            Extra {
                peer_secret: Some(peer.clone()),
                ..Extra::default()
            },
        );
        // the shared secret no longer opens the two routes of the exchange
        assert_eq!(get_with_auth(port, "/state?full=1", Some(&shared)).0, 401);
        assert_eq!(
            post_with_auth(
                port,
                "/merge",
                r#"{"entries":[{"key":"k","value":"v","time":5,"writer":2,"generation":1}]}"#,
                Some(&shared)
            )
            .0,
            401
        );
        assert_eq!(get_with_auth(port, "/state?full=1", Some(&peer)).0, 200);
        assert_eq!(
            post_with_auth(
                port,
                "/merge",
                r#"{"entries":[{"key":"k","value":"v","time":5,"writer":2,"generation":1}]}"#,
                Some(&peer)
            )
            .0,
            200
        );
        // the plain state still takes the shared secret and not the peer one
        assert_eq!(get_with_auth(port, "/state", Some(&shared)).0, 200);
        assert_eq!(get_with_auth(port, "/state", Some(&peer)).0, 401);
    }

    #[test]
    fn without_a_peer_secret_the_shared_one_covers_the_exchange_as_before() {
        let shared = "0123456789abcdef".to_string();
        let port = start_node(Some(shared.clone()), Extra::default());
        assert_eq!(get_with_auth(port, "/state?full=1", Some(&shared)).0, 200);
        assert_eq!(
            post_with_auth(
                port,
                "/merge",
                r#"{"entries":[{"key":"k","value":"v","time":5,"writer":2,"generation":1}]}"#,
                Some(&shared)
            )
            .0,
            200
        );
    }

    /// Waits for an observable effect; the limit is only the point where a hang is called a failure, so it is generous for a loaded machine.
    fn wait_for(what: &str, mut condition: impl FnMut() -> bool) {
        for _ in 0..600 {
            if condition() {
                return;
            }
            thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("timed out waiting for {what}");
    }

    fn gossip_to(peers: &[u16], push: bool) -> Extra {
        Extra {
            peer_secret: None,
            bootstrap: false,
            robot_state_stale_ms: DEFAULT_ROBOT_STATE_STALE_MS,
            max_generation_jump: DEFAULT_MAX_GENERATION_JUMP,
            gossip: Some(GossipConfig {
                peers: peers
                    .iter()
                    .map(|p| gossip::parse_peer(&format!("http://127.0.0.1:{p}")).unwrap())
                    .collect(),
                interval: std::time::Duration::from_millis(50),
                push,
            }),
            clock: None,
            metrics: false,
            tombstone_retention_ms: None,
            identity_key: None,
            journal_max_bytes: None,
            stats_require_secret: false,
        }
    }

    #[test]
    fn a_node_that_asks_a_peer_gets_its_writes_and_its_deletions() {
        let secret = "0123456789abcdef".to_string();
        let a = start_node(Some(secret.clone()), Extra::default());
        let scenario = r#"{"cells":[{"id":"a","writer":1,"writes":[
            {"key":"one","value":"1","time":2},
            {"key":"two","value":"2","time":3},
            {"key":"two","deleted":true,"time":4}]}]}"#;
        assert_eq!(
            post_with_auth(a, "/reconcile", scenario, Some(&secret)).0,
            200
        );
        let b = start_node(Some(secret.clone()), gossip_to(&[a], false));
        wait_for("B to hold what A wrote", || {
            let (status, body) = get_with_auth(b, "/state", Some(&secret));
            status == 200
                && serde_json::from_str::<serde_json::Value>(&body).unwrap() == json!({"one": "1"})
        });
        // the tombstone came over too: a stale add of "two" to B does not bring the key back
        let stale =
            r#"{"cells":[{"id":"b","writer":2,"writes":[{"key":"two","value":"old","time":3}]}]}"#;
        assert_eq!(post_with_auth(b, "/reconcile", stale, Some(&secret)).0, 200);
        let (_, body) = get_with_auth(b, "/state", Some(&secret));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap(),
            json!({"one": "1"})
        );
        let (_, stats) = get(b, "/stats");
        let stats: serde_json::Value = serde_json::from_str(&stats).unwrap();
        assert!(
            stats["peers"][0]["entriesPulled"].as_u64().unwrap() >= 2,
            "{stats}"
        );
        assert!(stats["peers"][0]["lastError"].is_null());
        assert!(stats["sync"]["merges"].as_u64().unwrap() >= 1);
    }

    fn with_retention(ms: u64) -> Extra {
        Extra {
            peer_secret: None,
            tombstone_retention_ms: Some(ms),
            ..Extra::default()
        }
    }

    fn start_node_at(state_path: Option<std::path::PathBuf>, extra: Extra) -> u16 {
        let server = bind("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        thread::spawn(move || {
            run_with(
                server,
                LwwMap::new(),
                state_path,
                None,
                crate::reconcile::DEFAULT_MAX_TIME_JUMP,
                extra,
            )
        });
        port
    }

    fn has_key(entries: &serde_json::Value, key: &str) -> bool {
        entries.as_array().unwrap().iter().any(|e| e["key"] == key)
    }

    fn purged(port: u16) -> u64 {
        let (_, stats) = get(port, "/stats");
        let stats: serde_json::Value = serde_json::from_str(&stats).unwrap();
        stats["sync"]["tombstonesPurged"].as_u64().unwrap()
    }

    const DELETED: &str = r#"{"cells":[{"id":"a","writer":1,"writes":[
        {"key":"one","value":"1","time":2},
        {"key":"two","value":"2","time":3},
        {"key":"two","deleted":true,"time":4}]}]}"#;

    #[test]
    fn with_a_retention_window_an_old_tombstone_is_dropped_and_a_live_key_is_not() {
        let port = start_node_at(None, with_retention(200));
        assert_eq!(post(port, "/reconcile", DELETED).0, 200);
        assert!(
            has_key(&full_entries(port), "two"),
            "a tombstone is kept until the window is over"
        );
        wait_for("the tombstone to be dropped", || purged(port) >= 1);
        let entries = full_entries(port);
        assert!(!has_key(&entries, "two"), "{entries}");
        assert!(has_key(&entries, "one"));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&get(port, "/state").1).unwrap(),
            json!({"one": "1"})
        );
    }

    #[test]
    fn without_a_retention_window_nothing_is_dropped_and_no_time_is_sent() {
        let port = start_node_at(None, Extra::default());
        assert_eq!(post(port, "/reconcile", DELETED).0, 200);
        thread::sleep(std::time::Duration::from_millis(500));
        let entries = full_entries(port);
        assert!(has_key(&entries, "two"));
        assert!(
            entries
                .as_array()
                .unwrap()
                .iter()
                .all(|e| e.get("deletedAtMs").is_none()),
            "{entries}"
        );
        assert_eq!(purged(port), 0);
    }

    #[test]
    fn with_a_window_the_tombstones_it_sends_carry_their_time() {
        let port = start_node_at(None, with_retention(3_600_000));
        let before = now_ms();
        assert_eq!(post(port, "/reconcile", DELETED).0, 200);
        let entries = full_entries(port);
        let two = entries
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["key"] == "two")
            .unwrap();
        let at = two["deletedAtMs"].as_u64().expect("a tombstone is dated");
        assert!(at >= before && at <= now_ms(), "{at}");
        let one = entries
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["key"] == "one")
            .unwrap();
        assert!(
            one.get("deletedAtMs").is_none(),
            "a live entry has no deletion time"
        );
    }

    #[test]
    fn a_tombstone_that_arrives_with_an_old_time_is_dropped_and_one_without_a_time_is_dated_on_arrival(
    ) {
        let port = start_node_at(None, with_retention(5_000));
        let old = r#"{"entries":[{"key":"old","value":null,"time":5,"writer":2,"generation":1,"deletedAtMs":1}]}"#;
        let bare =
            r#"{"entries":[{"key":"bare","value":null,"time":6,"writer":2,"generation":1}]}"#;
        let future = r#"{"entries":[{"key":"future","value":null,"time":7,"writer":2,"generation":1,"deletedAtMs":99999999999999}]}"#;
        for body in [old, bare, future] {
            assert_eq!(post(port, "/merge", body).0, 200, "{body}");
        }
        wait_for("the old tombstone to be dropped", || {
            !has_key(&full_entries(port), "old")
        });
        let entries = full_entries(port);
        let at = |key: &str| {
            entries
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["key"] == key)
                .unwrap()["deletedAtMs"]
                .as_u64()
                .unwrap()
        };
        assert!(at("bare") <= now_ms() && at("bare") > now_ms() - 5_000);
        assert!(
            at("future") <= now_ms(),
            "a time in the future is taken as now"
        );
    }

    #[test]
    fn the_drop_is_saved_and_survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("swarm-sync-retention-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let port = start_node_at(Some(path.clone()), with_retention(200));
        assert_eq!(post(port, "/reconcile", DELETED).0, 200);
        wait_for("the tombstone to be dropped", || purged(port) >= 1);
        let keys: Vec<String> = state_entries(&store::load(&path).unwrap())
            .into_iter()
            .map(|e| e.key)
            .collect();
        assert_eq!(keys, vec!["one".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_nodes_agree_on_the_time_of_a_delete_so_they_drop_it_together() {
        let a = start_node_at(None, with_retention(3_600_000));
        assert_eq!(post(a, "/reconcile", DELETED).0, 200);
        let mut extra = gossip_to(&[a], false);
        extra.tombstone_retention_ms = Some(3_600_000);
        let b = start_node_at(None, extra);
        wait_for("B to hold the tombstone", || {
            has_key(&full_entries(b), "two")
        });
        let time = |p: u16| {
            full_entries(p)
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["key"] == "two")
                .unwrap()["deletedAtMs"]
                .clone()
        };
        assert_eq!(
            time(a),
            time(b),
            "B took the time A reported, not its own clock"
        );
    }

    #[test]
    fn a_node_without_a_window_still_merges_what_a_node_with_one_sends() {
        let a = start_node_at(None, with_retention(3_600_000));
        assert_eq!(post(a, "/reconcile", DELETED).0, 200);
        let b = start_node_at(None, gossip_to(&[a], false));
        wait_for("B to hold the tombstone", || {
            has_key(&full_entries(b), "two")
        });
        let entries = full_entries(b);
        assert!(entries
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e.get("deletedAtMs").is_none()));
        let state =
            |p: u16| serde_json::from_str::<serde_json::Value>(&get(p, "/state").1).unwrap();
        assert_eq!(state(a), state(b));
    }

    #[test]
    fn two_nodes_that_ask_each_other_converge_and_push_sends_ours_too() {
        let a = start_node(None, Extra::default());
        let b = start_node(None, gossip_to(&[a], true));
        assert_eq!(post(a, "/reconcile", r#"{"cells":[{"id":"a","writer":1,"writes":[{"key":"from-a","value":"1","time":2}]}]}"#).0, 200);
        assert_eq!(post(b, "/reconcile", r#"{"cells":[{"id":"b","writer":2,"writes":[{"key":"from-b","value":"2","time":3}]}]}"#).0, 200);
        // B pulls A's state and pushes its own, so A ends up with both without asking
        wait_for("A and B to hold both keys", || {
            let state =
                |p: u16| serde_json::from_str::<serde_json::Value>(&get(p, "/state").1).unwrap();
            state(a) == json!({"from-a": "1", "from-b": "2"})
                && state(b) == json!({"from-a": "1", "from-b": "2"})
        });
        assert_eq!(full_entries(a), full_entries(b));
    }

    #[test]
    fn a_peer_that_is_down_or_wrong_is_recorded_and_does_not_stop_the_node() {
        // A port that was only bound and released can be handed to another test's node in the same run, which would then answer as a
        // healthy peer. So the port stays held for the whole test by a listener that accepts and hangs up: a peer that is "wrong"
        // in a way that fails at once and the same way every time.
        let wrong = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let dead = wrong.local_addr().unwrap().port();
        // it lives until the test process ends, which is what keeps the port taken
        std::thread::spawn(move || {
            for stream in wrong.incoming().flatten() {
                drop(stream);
            }
        });
        let node = start_node(None, gossip_to(&[dead], false));
        wait_for("the failure to be recorded", || {
            let (_, stats) = get(node, "/stats");
            let stats: serde_json::Value = serde_json::from_str(&stats).unwrap();
            stats["peers"][0]["lastError"].is_string()
        });
        assert_eq!(get(node, "/health").0, 200);
        assert_eq!(
            post(
                node,
                "/reconcile",
                r#"{"cells":[{"id":"a","writer":1,"writes":[{"key":"k","value":"v","time":1}]}]}"#
            )
            .0,
            200
        );
    }

    #[test]
    fn a_mission_is_written_with_its_attempt_plus_one_as_generation_and_the_newer_attempt_wins() {
        let node = start_node(None, Extra::default());
        let rec = |owner: &str, attempt: u64| {
            format!(
                r#"{{"mission_id":"m-1","status":"running","owner":"{owner}","attempt":{attempt}}}"#
            )
        };
        let body = |owner: &str, attempt: u64, generation: &str, time: u64| {
            let value = serde_json::to_string(&rec(owner, attempt)).unwrap();
            format!(
                r#"{{"cells":[{{"id":"c","writer":1,"writes":[{{"key":"mission/m-1","value":{value},"time":{time}{generation}}}]}}]}}"#
            )
        };
        // no generation, or the wrong one, is a 422
        assert_eq!(post(node, "/reconcile", &body("orch-a", 0, "", 5)).0, 422);
        assert_eq!(
            post(
                node,
                "/reconcile",
                &body("orch-a", 0, r#","generation":3"#, 5)
            )
            .0,
            422
        );
        // generation on an ordinary key is refused too
        let plain = r#"{"cells":[{"id":"c","writer":1,"writes":[{"key":"k","value":"v","time":5,"generation":1}]}]}"#;
        assert_eq!(post(node, "/reconcile", plain).0, 422);
        // attempt 0 late in time, then attempt 1 early in time: attempt 1 is what the node keeps
        assert_eq!(
            post(
                node,
                "/reconcile",
                &body("orch-a", 0, r#","generation":1"#, 900)
            )
            .0,
            200
        );
        assert_eq!(
            post(
                node,
                "/reconcile",
                &body("orch-b", 1, r#","generation":2"#, 20)
            )
            .0,
            200
        );
        let (_, state) = get(node, "/state");
        let state: serde_json::Value = serde_json::from_str(&state).unwrap();
        let kept = state["mission/m-1"].as_str().unwrap();
        assert!(kept.contains("orch-b"), "{kept}");
    }

    // ---- the measurement of the clock of the peers ----

    fn clock_to(peers: &[u16], secret_free: bool) -> Extra {
        let _ = secret_free;
        Extra {
            peer_secret: None,
            bootstrap: false,
            robot_state_stale_ms: DEFAULT_ROBOT_STATE_STALE_MS,
            max_generation_jump: DEFAULT_MAX_GENERATION_JUMP,
            gossip: None,
            clock: Some(ClockSync {
                config: crate::clocksync::ClockConfig {
                    interval_ms: 1_000,
                    ..crate::clocksync::ClockConfig::default()
                },
                peers: peers
                    .iter()
                    .map(|p| gossip::parse_peer(&format!("http://127.0.0.1:{p}")).unwrap())
                    .collect(),
            }),
            metrics: false,
            tombstone_retention_ms: None,
            identity_key: None,
            journal_max_bytes: None,
            stats_require_secret: false,
        }
    }

    #[test]
    fn time_is_an_unknown_path_and_stats_say_null_while_the_clock_sync_is_off() {
        let port = start_node(None, Extra::default());
        assert_eq!(get(port, "/time").0, 404);
        let (_, stats) = get(port, "/stats");
        let stats: serde_json::Value = serde_json::from_str(&stats).unwrap();
        assert!(stats["clock"].is_null(), "{stats}");
    }

    #[test]
    fn time_answers_the_two_instants_when_it_is_on_and_needs_the_secret_when_there_is_one() {
        let port = start_node(Some("s3".into()), clock_to(&[], true));
        assert_eq!(get(port, "/time").0, 401);
        let (status, body) = get_with_auth(port, "/time", Some("s3"));
        assert_eq!(status, 200, "{body}");
        let answer: serde_json::Value = serde_json::from_str(&body).unwrap();
        let (recv, send) = (
            answer["recv_us"].as_u64().unwrap(),
            answer["send_us"].as_u64().unwrap(),
        );
        assert!(send >= recv);
        let now = crate::clocksync::now_us();
        assert!(
            now.abs_diff(send) < 5_000_000,
            "the answer is a time of today"
        );
    }

    #[test]
    fn two_nodes_on_one_machine_measure_an_offset_near_zero() {
        let other = start_node(None, clock_to(&[], true));
        let node = start_node(None, clock_to(&[other], true));
        wait_for("a clock sample of the peer", || {
            let (_, stats) = get(node, "/stats");
            let stats: serde_json::Value = serde_json::from_str(&stats).unwrap();
            stats["clock"]["peers"][0]["samples"].as_u64().unwrap_or(0) >= 1
        });
        let (_, stats) = get(node, "/stats");
        let stats: serde_json::Value = serde_json::from_str(&stats).unwrap();
        let peer = &stats["clock"]["peers"][0];
        let offset = peer["offsetUs"].as_i64().unwrap();
        assert!(
            offset.abs() < 50_000,
            "same machine, same clock: {offset} us"
        );
        assert!(peer["rttMinUs"].as_u64().unwrap() < 1_000_000);
        assert_eq!(peer["probesRejected"], 0);
        assert!(peer["lastError"].is_null());
    }

    #[test]
    fn a_peer_without_clock_sync_is_recorded_as_an_error_and_does_not_stop_the_node() {
        let plain = start_node(None, Extra::default());
        let node = start_node(None, clock_to(&[plain], true));
        wait_for("the error of the peer", || {
            let (_, stats) = get(node, "/stats");
            let stats: serde_json::Value = serde_json::from_str(&stats).unwrap();
            stats["clock"]["peers"][0]["lastError"].is_string()
        });
        assert_eq!(get(node, "/health").0, 200);
    }

    fn state_of(port: u16) -> serde_json::Value {
        serde_json::from_str(&get(port, "/state").1).unwrap()
    }

    fn one_write(writer: u64, write: &str) -> String {
        format!(r#"{{"cells":[{{"id":"c{writer}","writer":{writer},"writes":[{write}]}}]}}"#)
    }

    #[test]
    fn a_value_a_peer_would_refuse_is_refused_when_it_is_written() {
        let port = start_test_server();
        let big = "x".repeat(70 * 1024);
        let scenario = one_write(1, &format!(r#"{{"key":"big","value":"{big}","time":1}}"#));
        let (status, body) = post(port, "/reconcile", &scenario);
        assert_eq!(status, 422, "{body}");
        assert_eq!(state_of(port), json!({}));
    }

    #[test]
    fn the_full_state_is_given_in_pages() {
        let port = start_test_server();
        for time in 1..=3 {
            let write = format!(r#"{{"key":"k{time}","value":"v","time":{time}}}"#);
            assert_eq!(post(port, "/reconcile", &one_write(1, &write)).0, 200);
        }
        let (_, first) = get(port, "/state?full=1&limit=2");
        let first: serde_json::Value = serde_json::from_str(&first).unwrap();
        assert_eq!(first["entries"].as_array().unwrap().len(), 2);
        let next = first["next"].as_str().expect("a cursor").to_string();
        let (_, last) = get(port, &format!("/state?full=1&limit=2&after={next}"));
        let last: serde_json::Value = serde_json::from_str(&last).unwrap();
        assert_eq!(last["entries"].as_array().unwrap().len(), 1);
        assert!(last["next"].is_null(), "{last}");
    }

    /// A POST whose announced body never arrives.
    fn stuck(port: u16, announced: &str) -> TcpStream {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let head = format!(
            "POST /reconcile HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {announced}\r\n\r\n"
        );
        stream.write_all(head.as_bytes()).unwrap();
        stream
    }

    fn health_answers_in_time(port: u16) -> bool {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(20)))
            .unwrap();
        stream
            .write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut first = [0u8; 12];
        stream.read_exact(&mut first).is_ok() && &first == b"HTTP/1.1 200"
    }

    #[test]
    fn health_answers_while_many_bodies_never_arrive() {
        let port = start_test_server();
        let _held: Vec<TcpStream> = (0..80).map(|_| stuck(port, "500000")).collect();
        thread::sleep(std::time::Duration::from_millis(300));
        assert!(health_answers_in_time(port));
    }

    #[test]
    fn a_body_announced_as_enormous_does_not_take_the_node_down() {
        let port = start_test_server();
        drop(stuck(port, "1000000000000000"));
        thread::sleep(std::time::Duration::from_millis(300));
        assert!(health_answers_in_time(port));
    }

    #[test]
    fn a_delete_sent_on_its_own_removes_a_key_that_had_several_lives() {
        let port = start_test_server();
        let lives = r#"{"key":"k","value":"v","time":2},{"key":"k","deleted":true,"time":3},{"key":"k","value":"w","time":4}"#;
        assert_eq!(post(port, "/reconcile", &one_write(1, lives)).0, 200);
        assert_eq!(state_of(port), json!({"k": "w"}));
        let delete = r#"{"key":"k","deleted":true,"time":6}"#;
        assert_eq!(post(port, "/reconcile", &one_write(2, delete)).0, 200);
        assert_eq!(state_of(port), json!({}));
    }

    #[test]
    fn with_only_the_key_of_the_server_an_anonymous_merge_is_refused() {
        let extra = Extra {
            identity_key: Some(vec![7u8; 32]),
            ..Extra::default()
        };
        let port = start_node(None, extra);
        let entry = r#"{"entries":[{"key":"k","value":"v","time":1,"writer":2,"generation":1}]}"#;
        let (status, body) = post(port, "/merge", entry);
        assert_eq!(status, 403, "{body}");
        assert_eq!(state_of(port), json!({}));
    }

    #[test]
    fn a_zone_that_is_held_is_not_taken_by_another_holder() {
        let port = start_test_server();
        let far = 4_000_000_000_000u64;
        let take = |holder: &str, writer: u64, time: u64| {
            let value =
                json!({"zone_id": "z", "holder": holder, "attempt": 0, "expires_at_ms": far})
                    .to_string();
            let write =
                json!({"key": "zone_reservation/z", "value": value, "time": time, "generation": 1});
            one_write(writer, &write.to_string())
        };
        assert_eq!(post(port, "/reconcile", &take("arm-1", 1, 5)).0, 200);
        let (status, body) = post(port, "/reconcile", &take("arm-2", 2, 6));
        assert_eq!(status, 409, "{body}");
        assert!(state_of(port)["zone_reservation/z"]
            .as_str()
            .unwrap()
            .contains("arm-1"));
    }

    #[test]
    fn a_robot_that_stopped_reporting_is_marked_and_an_older_state_is_refused() {
        let port = start_test_server();
        let key = "robot_state/arm-1";
        let (status, body) = post(
            port,
            "/reconcile",
            &robot_state_scenario(key, ROBOT_STATE, 1),
        );
        assert_eq!(status, 200, "{body}");
        let (_, ages) = get(port, "/state?ages=1");
        let ages: serde_json::Value = serde_json::from_str(&ages).unwrap();
        assert_eq!(ages["robots"][key]["stale"], true, "{ages}");
        let older = ROBOT_STATE.replace("2024-01-01", "2023-01-01");
        assert_ne!(older, ROBOT_STATE);
        let (status, body) = post(port, "/reconcile", &robot_state_scenario(key, &older, 9));
        assert_eq!(status, 409, "{body}");
    }

    #[test]
    fn thousands_of_empty_cells_are_refused_instead_of_copying_the_state() {
        let port = start_test_server();
        let cells: Vec<String> = (0..2000)
            .map(|i| format!(r#"{{"id":"c{i}","writer":1,"writes":[]}}"#))
            .collect();
        let (status, body) = post(
            port,
            "/reconcile",
            &format!(r#"{{"cells":[{}]}}"#, cells.join(",")),
        );
        assert_eq!(status, 422, "{body}");
    }
}
