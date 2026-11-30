//! ink-room: server-authoritative rooms for up to four players.
//!
//! Each room is one tokio task that owns an `ink_core::World` and ticks it at
//! 60 Hz, sending snapshots at 20 Hz. Clients place drawings by sending
//! strokes; the room fetches the recipe from the Reader (`ink-api`) itself,
//! recomputes the ink cost from the strokes and charges the player's own ink,
//! then spawns the drawing at a stated tick for everyone.
//!
//! Transport is WebSocket. WebTransport (QUIC datagrams for snapshots) is the
//! planned primary transport; the message protocol (`ink-proto`) is the same.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use ink_core::{apply_override, SpawnError, World, TICK_HZ};
use ink_geom::{canonical_hash, decode_strokes};
use ink_proto::{rle, ClientMsg, PlayerInfo, ServerMsg, MAX_PLAYERS, PROTOCOL_VERSION, SNAPSHOT_HZ};
use ink_reader::{read, Kind, Recipe};
use tokio::sync::{mpsc, oneshot};

/// A dropped player's slot is held this long, then freed.
pub const HOLD_TICKS: u32 = 60 * TICK_HZ;
/// An empty room closes after this long.
pub const EMPTY_TICKS: u32 = 60 * TICK_HZ;
const OUT_QUEUE: usize = 512;
const PLACE_COOLDOWN_TICKS: u32 = 20;
/// Spectators (stream overlays) per room; they don't take a player slot.
pub const MAX_SPECTATORS: usize = 32;
/// The player id spectators see in their Welcome.
pub const SPECTATOR: u8 = 255;

type Out = mpsc::Sender<Arc<Vec<u8>>>;

pub struct Config {
    /// ink-api base URL. Without it the room reads drawings on-device.
    pub api: Option<String>,
}

enum Cmd {
    Join { name: String, resume: [u8; 16], out: Out, reply: oneshot::Sender<Result<u8, String>> },
    Watch { out: Out, reply: oneshot::Sender<Result<u8, String>> },
    Leave { player: u8, out: Out },
    Place { player: u8, req: u32, strokes: Vec<u8>, recipe: Result<Recipe, String> },
    Erase { player: u8, x: f32, y: f32 },
}

#[derive(Clone)]
struct RoomHandle {
    tx: mpsc::Sender<Cmd>,
    players: Arc<Mutex<usize>>,
}

pub struct Rooms {
    map: Mutex<HashMap<String, RoomHandle>>,
    cfg: Config,
    http: reqwest::Client,
}

pub type SharedRooms = Arc<Rooms>;

pub fn router(cfg: Config) -> Router {
    let rooms = Arc::new(Rooms { map: Mutex::new(HashMap::new()), cfg, http: reqwest::Client::builder().timeout(Duration::from_secs(5)).build().unwrap() });
    Router::new()
        .route("/health", get(|| async { Json(serde_json::json!({ "ok": true, "protocol": PROTOCOL_VERSION })) }))
        .route("/rooms/{code}", get(room_info))
        .route("/ws", get(ws_upgrade))
        .with_state(rooms)
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("os randomness");
    b
}

fn new_code() -> String {
    const A: &[u8] = b"BCDFGHJKLMNPQRSTVWXZ";
    random_bytes::<5>().iter().map(|b| A[*b as usize % A.len()] as char).collect()
}

async fn room_info(State(rooms): State<SharedRooms>, Path(code): Path<String>) -> Json<serde_json::Value> {
    let h = rooms.map.lock().unwrap().get(&code.to_uppercase()).cloned();
    Json(match h {
        Some(h) => serde_json::json!({ "exists": true, "players": *h.players.lock().unwrap(), "max": MAX_PLAYERS }),
        None => serde_json::json!({ "exists": false }),
    })
}

async fn ws_upgrade(State(rooms): State<SharedRooms>, Query(q): Query<HashMap<String, String>>, ws: WebSocketUpgrade) -> impl IntoResponse {
    let code = q.get("room").cloned().unwrap_or_else(|| "new".into());
    let watch = q.get("watch").is_some_and(|v| v == "1");
    ws.max_message_size(512 * 1024).on_upgrade(move |socket| connection(rooms, code, watch, socket))
}

impl Rooms {
    fn get_or_create(self: &Arc<Self>, code: &str) -> Option<(String, RoomHandle)> {
        let mut map = self.map.lock().unwrap();
        if code.eq_ignore_ascii_case("new") {
            let mut c = new_code();
            while map.contains_key(&c) {
                c = new_code();
            }
            let h = spawn_room(self.clone(), c.clone());
            map.insert(c.clone(), h.clone());
            return Some((c, h));
        }
        let code = code.to_uppercase();
        map.get(&code).cloned().map(|h| (code, h))
    }

    /// Ask the Reader for this drawing's recipe: the cached one if any,
    /// otherwise have it read now. Falls back to on-device reading when no
    /// Reader is configured.
    async fn recipe_for(&self, strokes_bin: &[u8]) -> Result<Recipe, String> {
        let strokes = decode_strokes(strokes_bin).map_err(|e| format!("bad strokes: {e:?}"))?;
        let Some(api) = &self.cfg.api else { return Ok(read(&strokes)) };
        let hash = canonical_hash(&strokes);
        let url = format!("{api}/v1/recipes/{hash:016x}");
        let res = self.http.get(&url).send().await.map_err(|e| format!("reader unavailable: {e}"))?;
        let res = match res.status().as_u16() {
            200 => res,
            403 => return Err("blocked".into()),
            404 => {
                let r = self.http.post(format!("{api}/v1/read")).body(strokes_bin.to_vec()).send().await.map_err(|e| format!("reader unavailable: {e}"))?;
                if !r.status().is_success() {
                    return Err(format!("reader refused: {}", r.status()));
                }
                let v: serde_json::Value = r.json().await.map_err(|e| e.to_string())?;
                if v["blocked"] == true {
                    return Err("blocked".into());
                }
                self.http.get(&url).send().await.map_err(|e| format!("reader unavailable: {e}"))?
            }
            s => return Err(format!("reader error {s}")),
        };
        let bytes = res.bytes().await.map_err(|e| e.to_string())?;
        Recipe::decode(&bytes).ok_or_else(|| "reader sent a malformed recipe".into())
    }
}

async fn connection(rooms: SharedRooms, code: String, watch: bool, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    let send_now = |m: ServerMsg| Message::Binary(m.encode().into());
    // The first frame must be Hello.
    let hello = tokio::time::timeout(Duration::from_secs(10), stream.next()).await;
    let Ok(Some(Ok(Message::Binary(b)))) = hello else { return };
    let Ok(ClientMsg::Hello { version, name, resume }) = ClientMsg::decode(&b) else {
        let _ = sink.send(send_now(ServerMsg::Error { message: "expected hello".into() })).await;
        return;
    };
    if version != PROTOCOL_VERSION {
        let _ = sink.send(send_now(ServerMsg::Error { message: format!("protocol {version} unsupported; server speaks {PROTOCOL_VERSION}") })).await;
        return;
    }
    if watch && code.eq_ignore_ascii_case("new") {
        let _ = sink.send(send_now(ServerMsg::Error { message: "spectators join an existing room".into() })).await;
        return;
    }
    let Some((_code, room)) = rooms.get_or_create(&code) else {
        let _ = sink.send(send_now(ServerMsg::Error { message: "no such room".into() })).await;
        return;
    };
    let (out_tx, mut out_rx) = mpsc::channel::<Arc<Vec<u8>>>(OUT_QUEUE);
    let (reply_tx, reply_rx) = oneshot::channel();
    let name: String = name.chars().filter(|c| !c.is_control()).take(24).collect();
    let cmd = if watch { Cmd::Watch { out: out_tx.clone(), reply: reply_tx } } else { Cmd::Join { name, resume, out: out_tx.clone(), reply: reply_tx } };
    if room.tx.send(cmd).await.is_err() {
        let _ = sink.send(send_now(ServerMsg::Error { message: "room closed".into() })).await;
        return;
    }
    let player = match reply_rx.await {
        Ok(Ok(p)) => p,
        Ok(Err(e)) => {
            let _ = sink.send(send_now(ServerMsg::Error { message: e })).await;
            return;
        }
        Err(_) => return,
    };
    let writer = tokio::spawn(async move {
        while let Some(m) = out_rx.recv().await {
            if sink.send(Message::Binary(m.as_slice().to_vec().into())).await.is_err() {
                break;
            }
        }
    });
    while let Some(Ok(msg)) = stream.next().await {
        let Message::Binary(b) = msg else {
            if matches!(msg, Message::Close(_)) {
                break;
            }
            continue;
        };
        match ClientMsg::decode(&b) {
            // Spectators only watch.
            Ok(ClientMsg::Place { .. } | ClientMsg::Erase { .. }) if player == SPECTATOR => {}
            Ok(ClientMsg::Place { req, strokes, kind }) => {
                let rooms = rooms.clone();
                let tx = room.tx.clone();
                // Reading can take a moment; never block the room's tick loop on it.
                tokio::spawn(async move {
                    let recipe = rooms.recipe_for(&strokes).await.map(|r| match Kind::from_u8(kind) {
                        Some(k) => apply_override(r, k, decode_strokes(&strokes).map(|s| s.len()).unwrap_or(0)),
                        None => r,
                    });
                    let _ = tx.send(Cmd::Place { player, req, strokes, recipe }).await;
                });
            }
            Ok(ClientMsg::Erase { x, y }) => {
                let _ = room.tx.send(Cmd::Erase { player, x, y }).await;
            }
            Ok(ClientMsg::Ping { t }) => {
                let _ = out_tx.try_send(Arc::new(ServerMsg::Pong { t }.encode()));
            }
            Ok(ClientMsg::Hello { .. }) | Err(_) => {}
        }
    }
    let _ = room.tx.send(Cmd::Leave { player, out: out_tx }).await;
    writer.abort();
}

struct Player {
    name: String,
    token: [u8; 16],
    out: Option<Out>,
    left_at: Option<u32>,
    last_place: u32,
}

struct SpawnRecord {
    tick: u32,
    player: u8,
    origin: (f32, f32),
    strokes: Vec<u8>,
    recipe_json: String,
}

struct Room {
    code: String,
    seed: u32,
    world: World,
    players: [Option<Player>; MAX_PLAYERS],
    spectators: Vec<Out>,
    spawns: BTreeMap<u32, SpawnRecord>,
    empty_since: Option<u32>,
    snap: Vec<f32>,
    count: Arc<Mutex<usize>>,
}

fn spawn_room(rooms: SharedRooms, code: String) -> RoomHandle {
    let (tx, mut rx) = mpsc::channel::<Cmd>(256);
    let count = Arc::new(Mutex::new(0usize));
    let seed = u32::from_le_bytes(random_bytes::<4>());
    let mut room = Room {
        code: code.clone(),
        seed,
        world: World::new(seed as u64),
        players: [None, None, None, None],
        spectators: Vec::new(),
        spawns: BTreeMap::new(),
        empty_since: Some(0),
        snap: Vec::new(),
        count: count.clone(),
    };
    tracing::info!(room = %code, seed, "room opened");
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_micros(1_000_000 / TICK_HZ as u64));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Burst);
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    if !room.step() {
                        break;
                    }
                }
                Some(cmd) = rx.recv() => room.handle(cmd),
            }
        }
        rooms.map.lock().unwrap().remove(&room.code);
        tracing::info!(room = %room.code, "room closed");
    });
    RoomHandle { tx, players: count }
}

impl Room {
    fn send(&mut self, p: u8, m: &ServerMsg) {
        let bytes = Arc::new(m.encode());
        self.send_raw(p, bytes);
    }

    fn send_raw(&mut self, p: u8, bytes: Arc<Vec<u8>>) {
        if let Some(pl) = self.players[p as usize].as_mut() {
            if let Some(out) = &pl.out {
                if out.try_send(bytes).is_err() {
                    // A client that can't keep up is dropped; it reconnects and resyncs.
                    pl.out = None;
                    pl.left_at = Some(self.world.tick);
                }
            }
        }
    }

    fn broadcast(&mut self, m: &ServerMsg) {
        let bytes = Arc::new(m.encode());
        for p in 0..MAX_PLAYERS as u8 {
            self.send_raw(p, bytes.clone());
        }
        // Spectators that can't keep up are simply dropped.
        self.spectators.retain(|s| s.try_send(bytes.clone()).is_ok());
    }

    fn resync(&self) -> Vec<ServerMsg> {
        let mut v = vec![ServerMsg::Welcome {
            player: SPECTATOR,
            token: [0; 16],
            room: self.code.clone(),
            seed: self.seed,
            tick: self.world.tick,
            terrain: self.world.terrain.clone(),
        }];
        v.extend(self.spawns.iter().map(|(id, r)| ServerMsg::Spawn {
            id: *id,
            tick: r.tick,
            player: r.player,
            origin: r.origin,
            strokes: r.strokes.clone(),
            recipe_json: r.recipe_json.clone(),
        }));
        v.push(self.players_msg());
        v
    }

    fn players_msg(&self) -> ServerMsg {
        ServerMsg::Players {
            players: self
                .players
                .iter()
                .enumerate()
                .filter_map(|(i, p)| p.as_ref().map(|p| PlayerInfo { id: i as u8, name: p.name.clone(), connected: p.out.is_some() }))
                .collect(),
        }
    }

    fn update_count(&self) {
        *self.count.lock().unwrap() = self.players.iter().filter(|p| p.is_some()).count();
    }

    fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Join { name, resume, out, reply } => {
                // Resume a held slot, or take a free one.
                let slot = self
                    .players
                    .iter()
                    .position(|p| p.as_ref().is_some_and(|p| resume != [0; 16] && p.token == resume))
                    .or_else(|| self.players.iter().position(|p| p.is_none()));
                let Some(slot) = slot else {
                    let _ = reply.send(Err("room is full".into()));
                    return;
                };
                let resumed = self.players[slot].is_some();
                let token = if resumed { self.players[slot].as_ref().unwrap().token } else { random_bytes::<16>() };
                let name = if name.trim().is_empty() { format!("Player {}", slot + 1) } else { name };
                self.players[slot] = Some(Player { name, token, out: Some(out), left_at: None, last_place: 0 });
                self.empty_since = None;
                let _ = reply.send(Ok(slot as u8));
                let p = slot as u8;
                let welcome = ServerMsg::Welcome {
                    player: p,
                    token,
                    room: self.code.clone(),
                    seed: self.seed,
                    tick: self.world.tick,
                    terrain: self.world.terrain.clone(),
                };
                self.send(p, &welcome);
                // Full resync: every living drawing, then state.
                let records: Vec<ServerMsg> = self
                    .spawns
                    .iter()
                    .map(|(id, r)| ServerMsg::Spawn { id: *id, tick: r.tick, player: r.player, origin: r.origin, strokes: r.strokes.clone(), recipe_json: r.recipe_json.clone() })
                    .collect();
                for m in &records {
                    self.send(p, m);
                }
                self.send_snapshot();
                let ink = self.world.ink_of(Some(p));
                self.send(p, &ServerMsg::PlaceResult { req: 0, ok: true, error: String::new(), ink });
                let pm = self.players_msg();
                self.broadcast(&pm);
                self.update_count();
                tracing::info!(room = %self.code, player = p, resumed, "joined");
            }
            Cmd::Watch { out, reply } => {
                if self.spectators.len() >= MAX_SPECTATORS {
                    let _ = reply.send(Err("too many spectators".into()));
                    return;
                }
                let _ = reply.send(Ok(SPECTATOR));
                for m in self.resync() {
                    let _ = out.try_send(Arc::new(m.encode()));
                }
                self.spectators.push(out);
                self.empty_since = None;
            }
            Cmd::Leave { player: SPECTATOR, out } => {
                self.spectators.retain(|s| !s.same_channel(&out));
            }
            Cmd::Leave { player, out } => {
                if let Some(pl) = self.players[player as usize].as_mut() {
                    // Only the connection that holds the slot can release it.
                    if pl.out.as_ref().is_some_and(|o| o.same_channel(&out)) {
                        pl.out = None;
                        pl.left_at = Some(self.world.tick);
                        let pm = self.players_msg();
                        self.broadcast(&pm);
                    }
                }
            }
            Cmd::Place { player, req, strokes, recipe } => {
                let now = self.world.tick;
                let Some(pl) = self.players[player as usize].as_mut() else { return };
                if now.saturating_sub(pl.last_place) < PLACE_COOLDOWN_TICKS && pl.last_place != 0 {
                    let ink = self.world.ink_of(Some(player));
                    self.send(player, &ServerMsg::PlaceResult { req, ok: false, error: "too_fast".into(), ink });
                    return;
                }
                pl.last_place = now.max(1);
                let result = match (decode_strokes(&strokes), recipe) {
                    (Err(e), _) => Err(format!("bad strokes: {e:?}")),
                    (_, Err(e)) => Err(e),
                    (Ok(s), Ok(r)) => self.world.spawn_recipe_as(Some(player), s, r).map_err(|e| match e {
                        SpawnError::NotEnoughInk { .. } => "not_enough_ink".to_string(),
                        SpawnError::OverCanvasCap { .. } => "over_canvas_cap".to_string(),
                        SpawnError::BadRecipe => "bad_recipe".to_string(),
                        SpawnError::Empty => "empty".to_string(),
                    }),
                };
                let ink = self.world.ink_of(Some(player));
                match result {
                    Ok(info) => {
                        let recipe_json = self.world.entities[&info.id].recipe.to_json();
                        let rec = SpawnRecord { tick: now, player, origin: info.origin, strokes, recipe_json };
                        let m = ServerMsg::Spawn { id: info.id, tick: now, player, origin: rec.origin, strokes: rec.strokes.clone(), recipe_json: rec.recipe_json.clone() };
                        self.spawns.insert(info.id, rec);
                        self.broadcast(&m);
                        self.send(player, &ServerMsg::PlaceResult { req, ok: true, error: String::new(), ink });
                    }
                    Err(error) => self.send(player, &ServerMsg::PlaceResult { req, ok: false, error, ink }),
                }
            }
            Cmd::Erase { player, x, y } => {
                if self.players[player as usize].is_some() {
                    self.world.erase_at_as(Some(player), x, y);
                }
            }
        }
    }

    fn send_snapshot(&mut self) {
        let mut snap = std::mem::take(&mut self.snap);
        self.world.snapshot(&mut snap);
        let m = ServerMsg::Snapshot { snap };
        self.broadcast(&m);
        if let ServerMsg::Snapshot { snap } = m {
            self.snap = snap;
        }
    }

    /// One 60 Hz tick. Returns false when the room should close.
    fn step(&mut self) -> bool {
        self.world.step();
        let t = self.world.tick;
        if t % (TICK_HZ / SNAPSHOT_HZ) == 0 {
            self.send_snapshot();
        }
        if t % TICK_HZ == 0 {
            // Each player's own ink, once a second (req 0 = status, not a reply).
            for p in 0..MAX_PLAYERS as u8 {
                if self.players[p as usize].is_some() {
                    let ink = self.world.ink_of(Some(p));
                    self.send(p, &ServerMsg::PlaceResult { req: 0, ok: true, error: String::new(), ink });
                }
            }
        }
        if t % 24 == 0 {
            let m = ServerMsg::Grid { heat: rle(&self.world.heat), wet: rle(&self.world.wet) };
            self.broadcast(&m);
        }
        let ev = self.world.drain_events();
        let ev: Vec<String> = ev.into_iter().filter(|e| !e.contains("\"type\":\"spawn\"")).collect();
        if !ev.is_empty() {
            let m = ServerMsg::Events { json: format!("[{}]", ev.join(",")) };
            self.broadcast(&m);
        }
        // Forget drawings that left the world.
        let world = &self.world;
        self.spawns.retain(|id, _| world.entities.contains_key(id));
        // Free slots held too long.
        let mut changed = false;
        for p in self.players.iter_mut() {
            if p.as_ref().is_some_and(|p| p.left_at.is_some_and(|l| t.saturating_sub(l) > HOLD_TICKS)) {
                *p = None;
                changed = true;
            }
        }
        if changed {
            let pm = self.players_msg();
            self.broadcast(&pm);
            self.update_count();
        }
        // A stream overlay keeps its room alive.
        self.spectators.retain(|s| !s.is_closed());
        let anyone = self.players.iter().any(|p| p.as_ref().is_some_and(|p| p.out.is_some())) || !self.spectators.is_empty();
        if anyone {
            self.empty_since = None;
        } else {
            let since = *self.empty_since.get_or_insert(t);
            if t.saturating_sub(since) > EMPTY_TICKS {
                return false;
            }
        }
        true
    }
}
