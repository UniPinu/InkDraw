//! Rooms end to end over real WebSockets.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use ink_geom::{encode_strokes, Ink};
use ink_proto::{ClientMsg, ServerMsg, PROTOCOL_VERSION};
use ink_reader::samples::quadruped;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn server() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = ink_room::router(ink_room::Config { api: None });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("ws://{addr}/ws")
}

async fn send(ws: &mut Ws, m: ClientMsg) {
    ws.send(Message::Binary(m.encode().into())).await.unwrap();
}

/// Receive until `pred` matches, within `secs`.
async fn until(ws: &mut Ws, secs: u64, mut pred: impl FnMut(&ServerMsg) -> bool) -> ServerMsg {
    tokio::time::timeout(Duration::from_secs(secs), async {
        loop {
            match ws.next().await.expect("socket closed").unwrap() {
                Message::Binary(b) => {
                    let m = ServerMsg::decode(&b).expect("decodes");
                    if pred(&m) {
                        return m;
                    }
                }
                _ => continue,
            }
        }
    })
    .await
    .expect("timed out waiting for message")
}

async fn join(url: &str, room: &str, name: &str, resume: [u8; 16]) -> (Ws, u8, [u8; 16], String) {
    let (mut ws, _) = connect_async(format!("{url}?room={room}")).await.unwrap();
    send(&mut ws, ClientMsg::Hello { version: PROTOCOL_VERSION, name: name.into(), resume }).await;
    match until(&mut ws, 5, |m| matches!(m, ServerMsg::Welcome { .. } | ServerMsg::Error { .. })).await {
        ServerMsg::Welcome { player, token, room, terrain, .. } => {
            assert!(terrain.len() > 50);
            (ws, player, token, room)
        }
        other => panic!("not welcomed: {other:?}"),
    }
}

fn entity_x(snap: &[f32], id: u32) -> Option<f32> {
    let n = snap[1] as usize;
    let mut o = 3;
    for _ in 0..n {
        let ne = snap[o + 8] as usize;
        if snap[o] as u32 == id {
            return Some(snap[o + 3]);
        }
        o += 9 + ne;
    }
    None
}

#[tokio::test]
async fn four_players_share_a_room() {
    let url = server().await;
    let (mut a, pa, token_a, code) = join(&url, "new", "Ada", [0; 16]).await;
    assert_eq!(pa, 0);
    assert_eq!(code.len(), 5);
    let (mut b, pb, _, code_b) = join(&url, &code, "Bo", [0; 16]).await;
    assert_eq!((pb, code_b.as_str()), (1, code.as_str()));

    // Ada places a creature; both players see it spawn at the same tick.
    send(&mut a, ClientMsg::Place { req: 7, strokes: encode_strokes(&quadruped(Ink::Graphite, 900, 1600)), kind: 255 }).await;
    // The Spawn is broadcast first, then Ada's PlaceResult.
    let ServerMsg::Spawn { tick: tick_a, .. } = until(&mut a, 5, |m| matches!(m, ServerMsg::Spawn { .. })).await else { unreachable!() };
    let ServerMsg::PlaceResult { ok, ink, .. } = until(&mut a, 5, |m| matches!(m, ServerMsg::PlaceResult { req: 7, .. })).await else { unreachable!() };
    assert!(ok);
    assert!(ink < 40_000_000, "Ada paid for it from her own ink");
    let ServerMsg::Spawn { id, player, recipe_json, tick, .. } = until(&mut b, 5, |m| matches!(m, ServerMsg::Spawn { .. })).await else { unreachable!() };
    assert_eq!(player, 0);
    assert!(recipe_json.contains("\"kind\":\"leg\""));
    assert_eq!(tick, tick_a, "everyone sees it spawn at the same tick");

    // Bo's snapshots show it walking.
    let first = loop {
        if let ServerMsg::Snapshot { snap } = until(&mut b, 5, |m| matches!(m, ServerMsg::Snapshot { .. })).await {
            if let Some(x) = entity_x(&snap, id) {
                break x;
            }
        }
    };
    // Creatures choose when to rest, so watch for up to 12 s (240 snapshots).
    let mut moved = 0.0f32;
    for _ in 0..240 {
        if let ServerMsg::Snapshot { snap } = until(&mut b, 5, |m| matches!(m, ServerMsg::Snapshot { .. })).await {
            if let Some(x) = entity_x(&snap, id) {
                moved = moved.max((x - first).abs());
            }
        }
        if moved > 20.0 {
            break;
        }
    }
    assert!(moved > 20.0, "creature should walk: moved {moved} units");

    // Bo can't erase Ada's drawing.
    send(&mut b, ClientMsg::Erase { x: 900.0, y: 1600.0 }).await;
    tokio::time::sleep(Duration::from_millis(200)).await;

    // Ada drops and comes back with her token: same slot, full resync.
    drop(a);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (mut a2, pa2, _, _) = join(&url, &code, "Ada", token_a).await;
    assert_eq!(pa2, 0);
    let ServerMsg::Spawn { id: again, .. } = until(&mut a2, 5, |m| matches!(m, ServerMsg::Spawn { .. })).await else { unreachable!() };
    assert_eq!(again, id, "resync replays living drawings (and Bo's erase did nothing)");

    // Two more fill the room; a fifth is turned away.
    let (_c, pc, _, _) = join(&url, &code, "Cy", [0; 16]).await;
    let (_d, pd, _, _) = join(&url, &code, "Di", [0; 16]).await;
    assert_eq!((pc, pd), (2, 3));
    let (mut e, _) = connect_async(format!("{url}?room={code}")).await.unwrap();
    send(&mut e, ClientMsg::Hello { version: PROTOCOL_VERSION, name: "Ed".into(), resume: [0; 16] }).await;
    let ServerMsg::Error { message } = until(&mut e, 5, |m| matches!(m, ServerMsg::Error { .. })).await else { unreachable!() };
    assert_eq!(message, "room is full");
}

#[tokio::test]
async fn rejects_unknown_rooms_and_old_protocols() {
    let url = server().await;
    let (mut ws, _) = connect_async(format!("{url}?room=QQQQQ")).await.unwrap();
    send(&mut ws, ClientMsg::Hello { version: PROTOCOL_VERSION, name: "x".into(), resume: [0; 16] }).await;
    let ServerMsg::Error { message } = until(&mut ws, 5, |m| matches!(m, ServerMsg::Error { .. })).await else { unreachable!() };
    assert_eq!(message, "no such room");
    let (mut ws, _) = connect_async(format!("{url}?room=new")).await.unwrap();
    send(&mut ws, ClientMsg::Hello { version: 99, name: "x".into(), resume: [0; 16] }).await;
    let ServerMsg::Error { message } = until(&mut ws, 5, |m| matches!(m, ServerMsg::Error { .. })).await else { unreachable!() };
    assert!(message.contains("unsupported"));
}

#[tokio::test]
async fn spectators_watch_without_a_slot() {
    let url = server().await;
    let (mut a, _, _, code) = join(&url, "new", "Ada", [0; 16]).await;
    let (mut watcher, _) = connect_async(format!("{url}?room={code}&watch=1")).await.unwrap();
    send(&mut watcher, ClientMsg::Hello { version: PROTOCOL_VERSION, name: String::new(), resume: [0; 16] }).await;
    let ServerMsg::Welcome { player, .. } = until(&mut watcher, 5, |m| matches!(m, ServerMsg::Welcome { .. })).await else { unreachable!() };
    assert_eq!(player, ink_room::SPECTATOR);
    // Spectators can't place.
    send(&mut watcher, ClientMsg::Place { req: 1, strokes: encode_strokes(&quadruped(Ink::Graphite, 900, 1600)), kind: 255 }).await;
    // Ada's drawing reaches the spectator.
    send(&mut a, ClientMsg::Place { req: 2, strokes: encode_strokes(&quadruped(Ink::Red, 1500, 1600)), kind: 255 }).await;
    let ServerMsg::Spawn { player, .. } = until(&mut watcher, 5, |m| matches!(m, ServerMsg::Spawn { .. })).await else { unreachable!() };
    assert_eq!(player, 0, "only Ada's drawing spawned");
    // Four players can still join: the spectator took no slot.
    for n in ["B", "C", "D"] {
        join(&url, &code, n, [0; 16]).await;
    }
    let (mut late, _) = connect_async(format!("{url}?room=new&watch=1")).await.unwrap();
    send(&mut late, ClientMsg::Hello { version: PROTOCOL_VERSION, name: String::new(), resume: [0; 16] }).await;
    let ServerMsg::Error { .. } = until(&mut late, 5, |m| matches!(m, ServerMsg::Error { .. })).await else { unreachable!() };
}
