//! ink-proto: the compact binary protocol between clients and `ink-room`.
//!
//! Every message is one binary frame: a type byte, then fields in
//! little-endian. Strings are a u16 length plus UTF-8; byte blobs a u32
//! length plus bytes. The TypeScript mirror lives in
//! `apps/client/src/net/proto.ts`; `tests::golden_frames` pins the exact bytes
//! both sides must produce.

pub const PROTOCOL_VERSION: u16 = 1;
pub const MAX_PLAYERS: usize = 4;
/// Snapshots per second sent to clients (the room ticks at 60 Hz).
pub const SNAPSHOT_HZ: u32 = 20;

#[derive(Clone, Debug, PartialEq)]
pub enum ClientMsg {
    /// First message on a connection. `resume` is a token from an earlier
    /// Welcome (all zeros for a new player).
    Hello { version: u16, name: String, resume: [u8; 16] },
    /// Place a drawing. The room fetches the recipe from the Reader itself;
    /// `kind` is a kind override (255 = as read).
    Place { req: u32, strokes: Vec<u8>, kind: u8 },
    Erase { x: f32, y: f32 },
    Ping { t: f64 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlayerInfo {
    pub id: u8,
    pub name: String,
    pub connected: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ServerMsg {
    Welcome { player: u8, token: [u8; 16], room: String, seed: u32, tick: u32, terrain: Vec<(f32, f32)> },
    /// A drawing entered the world at `tick`. Sent to everyone, and replayed
    /// to anyone who (re)joins.
    Spawn { id: u32, tick: u32, player: u8, origin: (f32, f32), strokes: Vec<u8>, recipe_json: String },
    /// Render snapshot, same layout as `ink_core::World::snapshot`.
    Snapshot { snap: Vec<f32> },
    /// Chemistry grid, run-length encoded.
    Grid { heat: Vec<u8>, wet: Vec<u8> },
    PlaceResult { req: u32, ok: bool, error: String, ink: u64 },
    Players { players: Vec<PlayerInfo> },
    Events { json: String },
    Pong { t: f64 },
    Error { message: String },
}

#[derive(Debug, PartialEq, Eq)]
pub struct DecodeError;

struct W(Vec<u8>);
impl W {
    fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    fn u16(&mut self, v: u16) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u64(&mut self, v: u64) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn f32(&mut self, v: f32) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn f64(&mut self, v: f64) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn str(&mut self, s: &str) -> &mut Self {
        let b = &s.as_bytes()[..s.len().min(u16::MAX as usize)];
        self.u16(b.len() as u16);
        self.0.extend_from_slice(b);
        self
    }
    fn blob(&mut self, b: &[u8]) -> &mut Self {
        self.u32(b.len() as u32);
        self.0.extend_from_slice(b);
        self
    }
}

struct R<'a> {
    b: &'a [u8],
    o: usize,
}
impl<'a> R<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        let s = self.b.get(self.o..self.o + n).ok_or(DecodeError)?;
        self.o += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, DecodeError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, DecodeError> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, DecodeError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, DecodeError> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn f32(&mut self) -> Result<f32, DecodeError> {
        Ok(f32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn f64(&mut self) -> Result<f64, DecodeError> {
        Ok(f64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn str(&mut self) -> Result<String, DecodeError> {
        let n = self.u16()? as usize;
        String::from_utf8(self.take(n)?.to_vec()).map_err(|_| DecodeError)
    }
    fn blob(&mut self, max: usize) -> Result<Vec<u8>, DecodeError> {
        let n = self.u32()? as usize;
        if n > max {
            return Err(DecodeError);
        }
        Ok(self.take(n)?.to_vec())
    }
    fn end(&self) -> Result<(), DecodeError> {
        if self.o == self.b.len() { Ok(()) } else { Err(DecodeError) }
    }
}

const MAX_STROKE_BYTES: usize = 2 + 64 * (4 + 1024 * 4);

impl ClientMsg {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W(Vec::new());
        match self {
            ClientMsg::Hello { version, name, resume } => {
                w.u8(1).u16(*version).str(name);
                w.0.extend_from_slice(resume);
            }
            ClientMsg::Place { req, strokes, kind } => {
                w.u8(2).u32(*req).u8(*kind).blob(strokes);
            }
            ClientMsg::Erase { x, y } => {
                w.u8(3).f32(*x).f32(*y);
            }
            ClientMsg::Ping { t } => {
                w.u8(5).f64(*t);
            }
        }
        w.0
    }

    pub fn decode(b: &[u8]) -> Result<ClientMsg, DecodeError> {
        let mut r = R { b, o: 0 };
        let m = match r.u8()? {
            1 => {
                let version = r.u16()?;
                let name = r.str()?;
                let resume: [u8; 16] = r.take(16)?.try_into().unwrap();
                ClientMsg::Hello { version, name, resume }
            }
            2 => {
                let req = r.u32()?;
                let kind = r.u8()?;
                ClientMsg::Place { req, kind, strokes: r.blob(MAX_STROKE_BYTES)? }
            }
            3 => ClientMsg::Erase { x: r.f32()?, y: r.f32()? },
            5 => ClientMsg::Ping { t: r.f64()? },
            _ => return Err(DecodeError),
        };
        r.end()?;
        Ok(m)
    }
}

impl ServerMsg {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W(Vec::new());
        match self {
            ServerMsg::Welcome { player, token, room, seed, tick, terrain } => {
                w.u8(101).u8(*player);
                w.0.extend_from_slice(token);
                w.str(room).u32(*seed).u32(*tick).u32(terrain.len() as u32);
                for (x, y) in terrain {
                    w.f32(*x).f32(*y);
                }
            }
            ServerMsg::Spawn { id, tick, player, origin, strokes, recipe_json } => {
                w.u8(102).u32(*id).u32(*tick).u8(*player).f32(origin.0).f32(origin.1).blob(strokes).str(recipe_json);
            }
            ServerMsg::Snapshot { snap } => {
                w.u8(103).u32(snap.len() as u32);
                for v in snap {
                    w.f32(*v);
                }
            }
            ServerMsg::Grid { heat, wet } => {
                w.u8(104).blob(heat).blob(wet);
            }
            ServerMsg::PlaceResult { req, ok, error, ink } => {
                w.u8(105).u32(*req).u8(*ok as u8).str(error).u64(*ink);
            }
            ServerMsg::Players { players } => {
                w.u8(106).u8(players.len() as u8);
                for p in players {
                    w.u8(p.id).str(&p.name).u8(p.connected as u8);
                }
            }
            ServerMsg::Events { json } => {
                w.u8(107).str(json);
            }
            ServerMsg::Pong { t } => {
                w.u8(108).f64(*t);
            }
            ServerMsg::Error { message } => {
                w.u8(109).str(message);
            }
        }
        w.0
    }

    pub fn decode(b: &[u8]) -> Result<ServerMsg, DecodeError> {
        let mut r = R { b, o: 0 };
        let m = match r.u8()? {
            101 => {
                let player = r.u8()?;
                let token: [u8; 16] = r.take(16)?.try_into().unwrap();
                let room = r.str()?;
                let (seed, tick) = (r.u32()?, r.u32()?);
                let n = r.u32()? as usize;
                let mut terrain = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    terrain.push((r.f32()?, r.f32()?));
                }
                ServerMsg::Welcome { player, token, room, seed, tick, terrain }
            }
            102 => ServerMsg::Spawn {
                id: r.u32()?,
                tick: r.u32()?,
                player: r.u8()?,
                origin: (r.f32()?, r.f32()?),
                strokes: r.blob(MAX_STROKE_BYTES)?,
                recipe_json: r.str()?,
            },
            103 => {
                let n = r.u32()? as usize;
                let mut snap = Vec::with_capacity(n.min(1 << 16));
                for _ in 0..n {
                    snap.push(r.f32()?);
                }
                ServerMsg::Snapshot { snap }
            }
            104 => ServerMsg::Grid { heat: r.blob(1 << 16)?, wet: r.blob(1 << 16)? },
            105 => ServerMsg::PlaceResult { req: r.u32()?, ok: r.u8()? != 0, error: r.str()?, ink: r.u64()? },
            106 => {
                let n = r.u8()? as usize;
                let mut players = Vec::with_capacity(n);
                for _ in 0..n {
                    players.push(PlayerInfo { id: r.u8()?, name: r.str()?, connected: r.u8()? != 0 });
                }
                ServerMsg::Players { players }
            }
            107 => ServerMsg::Events { json: r.str()? },
            108 => ServerMsg::Pong { t: r.f64()? },
            109 => ServerMsg::Error { message: r.str()? },
            _ => return Err(DecodeError),
        };
        r.end()?;
        Ok(m)
    }
}

/// Run-length encoding for the mostly-empty chemistry grids: (count, value) pairs.
pub fn rle(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < data.len() {
        let v = data[i];
        let mut n = 1;
        while i + n < data.len() && data[i + n] == v && n < 255 {
            n += 1;
        }
        out.push(n as u8);
        out.push(v);
        i += n;
    }
    out
}

pub fn unrle(data: &[u8]) -> Vec<u8> {
    data.chunks_exact(2).flat_map(|c| std::iter::repeat_n(c[1], c[0] as usize)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips() {
        let cm = [
            ClientMsg::Hello { version: 1, name: "Robin".into(), resume: [7; 16] },
            ClientMsg::Place { req: 9, strokes: vec![1, 0, 0, 0, 1, 0, 5, 0, 6, 0], kind: 255 },
            ClientMsg::Erase { x: 1.5, y: -2.0 },
            ClientMsg::Ping { t: 12.25 },
        ];
        for m in cm {
            assert_eq!(ClientMsg::decode(&m.encode()).unwrap(), m);
        }
        let sm = [
            ServerMsg::Welcome { player: 2, token: [3; 16], room: "ABCD".into(), seed: 77, tick: 5, terrain: vec![(0.0, 1.0), (2.0, 3.0)] },
            ServerMsg::Spawn { id: 4, tick: 99, player: 1, origin: (10.0, 20.0), strokes: vec![1, 2], recipe_json: "{}".into() },
            ServerMsg::Snapshot { snap: vec![1.0, 2.0, 3.5] },
            ServerMsg::Grid { heat: rle(&[0, 0, 0, 9]), wet: vec![] },
            ServerMsg::PlaceResult { req: 3, ok: false, error: "not_enough_ink".into(), ink: 12 },
            ServerMsg::Players { players: vec![PlayerInfo { id: 0, name: "A".into(), connected: true }] },
            ServerMsg::Events { json: "[]".into() },
            ServerMsg::Pong { t: 1.0 },
            ServerMsg::Error { message: "room full".into() },
        ];
        for m in sm {
            assert_eq!(ServerMsg::decode(&m.encode()).unwrap(), m);
        }
        assert!(ClientMsg::decode(&[2, 0]).is_err());
        assert!(ClientMsg::decode(&[5, 0, 0, 0, 0, 0, 0, 0, 0, 99]).is_err(), "trailing bytes are rejected");
    }

    #[test]
    fn rle_roundtrips() {
        let mut d = vec![0u8; 2304];
        d[100] = 200;
        d[101] = 200;
        let e = rle(&d);
        assert!(e.len() < 60);
        assert_eq!(unrle(&e), d);
    }

    /// Exact bytes the TypeScript mirror is tested against.
    #[test]
    fn golden_frames() {
        assert_eq!(hex(&ClientMsg::Hello { version: 1, name: "Al".into(), resume: [0; 16] }.encode()), "0101000200416c00000000000000000000000000000000");
        assert_eq!(hex(&ClientMsg::Place { req: 1, strokes: vec![9], kind: 255 }.encode()), "0201000000ff0100000009");
        assert_eq!(hex(&ServerMsg::PlaceResult { req: 1, ok: true, error: String::new(), ink: 5 }.encode()), "69010000000100000500000000000000");
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }
}
