//! Input logs: replays, clips and duels.
//!
//! A world is a pure function of its seed and the inputs applied at stated
//! ticks, so a log of those inputs is a complete recording: a few kilobytes
//! per minute. Replaying it on any build with the same balance data gives the
//! same state hash, tick for tick.

use crate::balance::BALANCE_HASH;

const MAGIC: u32 = 0x474c_5749; // "IWLG"
const VERSION: u16 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Page = 0,
    Arena = 1,
}

#[derive(Clone, Debug, PartialEq)]
pub enum LogEvent {
    Spawn { tick: u32, owner: Option<u8>, strokes: Vec<u8>, recipe: Vec<u8> },
    Erase { tick: u32, owner: Option<u8>, x: f32, y: f32 },
}

impl LogEvent {
    pub fn tick(&self) -> u32 {
        match self {
            LogEvent::Spawn { tick, .. } | LogEvent::Erase { tick, .. } => *tick,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Log {
    pub mode: Mode,
    pub seed: u64,
    pub balance_hash: u64,
    pub events: Vec<LogEvent>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum LogError {
    Malformed,
    /// Recorded with different balance data: it would not replay identically.
    WrongBalance,
}

impl Log {
    pub fn new(mode: Mode, seed: u64) -> Log {
        Log { mode, seed, balance_hash: BALANCE_HASH, events: Vec::new() }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&MAGIC.to_le_bytes());
        v.extend_from_slice(&VERSION.to_le_bytes());
        v.push(self.mode as u8);
        v.extend_from_slice(&self.seed.to_le_bytes());
        v.extend_from_slice(&self.balance_hash.to_le_bytes());
        v.extend_from_slice(&(self.events.len() as u32).to_le_bytes());
        for e in &self.events {
            match e {
                LogEvent::Spawn { tick, owner, strokes, recipe } => {
                    v.push(1);
                    v.extend_from_slice(&tick.to_le_bytes());
                    v.push(owner.unwrap_or(255));
                    v.extend_from_slice(&(strokes.len() as u32).to_le_bytes());
                    v.extend_from_slice(strokes);
                    v.extend_from_slice(&(recipe.len() as u32).to_le_bytes());
                    v.extend_from_slice(recipe);
                }
                LogEvent::Erase { tick, owner, x, y } => {
                    v.push(2);
                    v.extend_from_slice(&tick.to_le_bytes());
                    v.push(owner.unwrap_or(255));
                    v.extend_from_slice(&x.to_le_bytes());
                    v.extend_from_slice(&y.to_le_bytes());
                }
            }
        }
        v
    }

    pub fn decode(b: &[u8]) -> Result<Log, LogError> {
        let mut o = 0usize;
        let mut take = |n: usize| -> Result<&[u8], LogError> {
            let s = b.get(o..o + n).ok_or(LogError::Malformed)?;
            o += n;
            Ok(s)
        };
        let u32_ = |s: &[u8]| u32::from_le_bytes(s.try_into().unwrap());
        if u32_(take(4)?) != MAGIC || u16::from_le_bytes(take(2)?.try_into().unwrap()) != VERSION {
            return Err(LogError::Malformed);
        }
        let mode = match take(1)?[0] {
            0 => Mode::Page,
            1 => Mode::Arena,
            _ => return Err(LogError::Malformed),
        };
        let seed = u64::from_le_bytes(take(8)?.try_into().unwrap());
        let balance_hash = u64::from_le_bytes(take(8)?.try_into().unwrap());
        let n = u32_(take(4)?) as usize;
        if n > 100_000 {
            return Err(LogError::Malformed);
        }
        let mut events = Vec::with_capacity(n);
        let mut last = 0u32;
        for _ in 0..n {
            let kind = take(1)?[0];
            let tick = u32_(take(4)?);
            if tick < last {
                return Err(LogError::Malformed);
            }
            last = tick;
            let owner = match take(1)?[0] {
                255 => None,
                p => Some(p),
            };
            events.push(match kind {
                1 => {
                    let ns = u32_(take(4)?) as usize;
                    let strokes = take(ns)?.to_vec();
                    let nr = u32_(take(4)?) as usize;
                    let recipe = take(nr)?.to_vec();
                    LogEvent::Spawn { tick, owner, strokes, recipe }
                }
                2 => {
                    let x = f32::from_le_bytes(take(4)?.try_into().unwrap());
                    let y = f32::from_le_bytes(take(4)?.try_into().unwrap());
                    LogEvent::Erase { tick, owner, x, y }
                }
                _ => return Err(LogError::Malformed),
            });
        }
        if o != b.len() {
            return Err(LogError::Malformed);
        }
        if balance_hash != BALANCE_HASH {
            return Err(LogError::WrongBalance);
        }
        Ok(Log { mode, seed, balance_hash, events })
    }
}
