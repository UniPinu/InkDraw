//! Persistence. PostgreSQL is the system of record; an in-memory store with
//! the same semantics backs tests and the no-database dev mode.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use sqlx::postgres::PgPoolOptions;
use sqlx::{PgPool, Row};

#[derive(Clone, Debug, PartialEq)]
pub struct StoredRecipe {
    pub recipe: Vec<u8>,
    pub recipe_json: serde_json::Value,
    pub source: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GuardianDecision {
    pub verdict: String,
    pub categories: Vec<String>,
    pub reason: String,
    pub source: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub log: Vec<u8>,
    pub start: i32,
    pub end: i32,
    pub mode: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DuelRow {
    pub a_entry: i64,
    pub b_entry: Option<i64>,
    pub seed: i64,
    pub winner: Option<i16>,
    pub ticks: i32,
    pub final_hash: i64,
    pub clip_id: Option<String>,
}

#[derive(Default)]
pub struct Mem {
    pub(crate) identity: crate::store_identity::MemIdentity,
    pub(crate) entry_accounts: BTreeMap<i64, i64>,
    clips: BTreeMap<String, Clip>,
    entries: Vec<(i64, i64, String)>,
    duels: BTreeMap<String, DuelRow>,
    drawings: BTreeMap<i64, Vec<u8>>,
    recipes: BTreeMap<(i64, i32), StoredRecipe>,
    guardian: BTreeMap<i64, GuardianDecision>,
    reviews: Vec<(i64, i64, String, String)>,
}

#[derive(Clone)]
pub enum Store {
    Pg(PgPool),
    Mem(Arc<Mutex<Mem>>),
}

/// Hashes are u64 in the core; Postgres has no unsigned type, so the bits are
/// stored as i64.
pub fn key(hash: u64) -> i64 {
    hash as i64
}

impl Store {
    pub async fn connect(url: &str) -> anyhow::Result<Store> {
        let pool = PgPoolOptions::new().max_connections(16).connect(url).await?;
        sqlx::migrate!("./migrations").run(&pool).await?;
        Ok(Store::Pg(pool))
    }

    pub fn memory() -> Store {
        Store::Mem(Arc::new(Mutex::new(Mem::default())))
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Store::Pg(_) => "postgres",
            Store::Mem(_) => "memory",
        }
    }

    pub async fn put_drawing(&self, hash: u64, strokes: &[u8]) -> anyhow::Result<()> {
        match self {
            Store::Pg(p) => {
                sqlx::query("insert into drawings (hash, strokes) values ($1, $2) on conflict (hash) do nothing")
                    .bind(key(hash))
                    .bind(strokes)
                    .execute(p)
                    .await?;
            }
            Store::Mem(m) => {
                m.lock().unwrap().drawings.entry(key(hash)).or_insert_with(|| strokes.to_vec());
            }
        }
        Ok(())
    }

    pub async fn get_drawing(&self, hash: u64) -> anyhow::Result<Option<Vec<u8>>> {
        Ok(match self {
            Store::Pg(p) => sqlx::query("select strokes from drawings where hash = $1")
                .bind(key(hash))
                .fetch_optional(p)
                .await?
                .map(|r| r.get::<Vec<u8>, _>(0)),
            Store::Mem(m) => m.lock().unwrap().drawings.get(&key(hash)).cloned(),
        })
    }

    pub async fn get_recipe(&self, hash: u64, version: u16) -> anyhow::Result<Option<StoredRecipe>> {
        Ok(match self {
            Store::Pg(p) => sqlx::query("select recipe, recipe_json, source from recipes where hash = $1 and reader_version = $2")
                .bind(key(hash))
                .bind(version as i32)
                .fetch_optional(p)
                .await?
                .map(|r| StoredRecipe { recipe: r.get(0), recipe_json: r.get(1), source: r.get(2) }),
            Store::Mem(m) => m.lock().unwrap().recipes.get(&(key(hash), version as i32)).cloned(),
        })
    }

    /// Insert-if-absent. Returns whichever recipe is stored afterwards, so two
    /// racing readers agree on one immutable answer.
    pub async fn put_recipe(&self, hash: u64, version: u16, r: StoredRecipe) -> anyhow::Result<StoredRecipe> {
        match self {
            Store::Pg(p) => {
                sqlx::query(
                    "insert into recipes (hash, reader_version, recipe, recipe_json, source) values ($1, $2, $3, $4, $5) \
                     on conflict (hash, reader_version) do nothing",
                )
                .bind(key(hash))
                .bind(version as i32)
                .bind(&r.recipe)
                .bind(&r.recipe_json)
                .bind(&r.source)
                .execute(p)
                .await?;
                Ok(self.get_recipe(hash, version).await?.unwrap_or(r))
            }
            Store::Mem(m) => Ok(m.lock().unwrap().recipes.entry((key(hash), version as i32)).or_insert(r).clone()),
        }
    }

    pub async fn get_guardian(&self, hash: u64) -> anyhow::Result<Option<GuardianDecision>> {
        Ok(match self {
            Store::Pg(p) => sqlx::query("select verdict, categories, reason, source from guardian_decisions where hash = $1")
                .bind(key(hash))
                .fetch_optional(p)
                .await?
                .map(|r| GuardianDecision { verdict: r.get(0), categories: r.get(1), reason: r.get(2), source: r.get(3) }),
            Store::Mem(m) => m.lock().unwrap().guardian.get(&key(hash)).cloned(),
        })
    }

    pub async fn put_guardian(&self, hash: u64, d: &GuardianDecision) -> anyhow::Result<()> {
        match self {
            Store::Pg(p) => {
                sqlx::query(
                    "insert into guardian_decisions (hash, verdict, categories, reason, source) values ($1, $2, $3, $4, $5) \
                     on conflict (hash) do nothing",
                )
                .bind(key(hash))
                .bind(&d.verdict)
                .bind(&d.categories)
                .bind(&d.reason)
                .bind(&d.source)
                .execute(p)
                .await?;
            }
            Store::Mem(m) => {
                m.lock().unwrap().guardian.entry(key(hash)).or_insert_with(|| d.clone());
            }
        }
        Ok(())
    }

    pub async fn enqueue_review(&self, hash: u64, reason: &str) -> anyhow::Result<()> {
        match self {
            Store::Pg(p) => {
                sqlx::query("insert into review_queue (hash, reason) values ($1, $2)").bind(key(hash)).bind(reason).execute(p).await?;
            }
            Store::Mem(m) => {
                let mut m = m.lock().unwrap();
                let id = m.reviews.len() as i64 + 1;
                m.reviews.push((id, key(hash), reason.to_string(), "open".into()));
            }
        }
        Ok(())
    }

    pub async fn open_reviews(&self) -> anyhow::Result<Vec<(i64, u64, String)>> {
        Ok(match self {
            Store::Pg(p) => sqlx::query("select id, hash, reason from review_queue where status = 'open' order by id limit 100")
                .fetch_all(p)
                .await?
                .into_iter()
                .map(|r| (r.get::<i64, _>(0), r.get::<i64, _>(1) as u64, r.get::<String, _>(2)))
                .collect(),
            Store::Mem(m) => m
                .lock()
                .unwrap()
                .reviews
                .iter()
                .filter(|r| r.3 == "open")
                .map(|r| (r.0, r.1 as u64, r.2.clone()))
                .collect(),
        })
    }
}

impl Store {
    pub async fn put_clip(&self, id: &str, c: &Clip) -> anyhow::Result<()> {
        match self {
            Store::Pg(p) => {
                sqlx::query("insert into clips (id, log, start_tick, end_tick, mode) values ($1, $2, $3, $4, $5)")
                    .bind(id)
                    .bind(&c.log)
                    .bind(c.start)
                    .bind(c.end)
                    .bind(&c.mode)
                    .execute(p)
                    .await?;
            }
            Store::Mem(m) => {
                m.lock().unwrap().clips.insert(id.to_string(), c.clone());
            }
        }
        Ok(())
    }

    pub async fn get_clip(&self, id: &str) -> anyhow::Result<Option<Clip>> {
        Ok(match self {
            Store::Pg(p) => sqlx::query("select log, start_tick, end_tick, mode from clips where id = $1")
                .bind(id)
                .fetch_optional(p)
                .await?
                .map(|r| Clip { log: r.get(0), start: r.get(1), end: r.get(2), mode: r.get(3) }),
            Store::Mem(m) => m.lock().unwrap().clips.get(id).cloned(),
        })
    }

    pub async fn add_duel_entry(&self, hash: u64, name: &str, player: Option<&str>) -> anyhow::Result<i64> {
        Ok(match self {
            Store::Pg(p) => sqlx::query("insert into duel_entries (hash, name, player) values ($1, $2, $3) returning id")
                .bind(key(hash))
                .bind(name)
                .bind(player)
                .fetch_one(p)
                .await?
                .get(0),
            Store::Mem(m) => {
                let mut m = m.lock().unwrap();
                let id = m.entries.len() as i64 + 1;
                m.entries.push((id, key(hash), name.to_string()));
                id
            }
        })
    }

    /// Recent fighters from other drawings, newest first (up to 50).
    pub async fn recent_entries(&self, exclude_hash: u64) -> anyhow::Result<Vec<(i64, u64, String)>> {
        Ok(match self {
            Store::Pg(p) => sqlx::query(
                "select distinct on (hash) id, hash, name from duel_entries where hash <> $1 order by hash, id desc",
            )
            .bind(key(exclude_hash))
            .fetch_all(p)
            .await?
            .into_iter()
            .map(|r| (r.get::<i64, _>(0), r.get::<i64, _>(1) as u64, r.get::<String, _>(2)))
            .collect::<Vec<_>>(),
            Store::Mem(m) => m
                .lock()
                .unwrap()
                .entries
                .iter()
                .rev()
                .filter(|e| e.1 != key(exclude_hash))
                .take(50)
                .map(|e| (e.0, e.1 as u64, e.2.clone()))
                .collect(),
        })
    }

    pub async fn put_duel(&self, id: &str, d: &DuelRow) -> anyhow::Result<()> {
        match self {
            Store::Pg(p) => {
                sqlx::query(
                    "insert into duels (id, a_entry, b_entry, seed, winner, ticks, final_hash, clip_id) values ($1, $2, $3, $4, $5, $6, $7, $8)",
                )
                .bind(id)
                .bind(d.a_entry)
                .bind(d.b_entry)
                .bind(d.seed)
                .bind(d.winner)
                .bind(d.ticks)
                .bind(d.final_hash)
                .bind(&d.clip_id)
                .execute(p)
                .await?;
            }
            Store::Mem(m) => {
                m.lock().unwrap().duels.insert(id.to_string(), d.clone());
            }
        }
        Ok(())
    }

    pub async fn get_duel(&self, id: &str) -> anyhow::Result<Option<DuelRow>> {
        Ok(match self {
            Store::Pg(p) => sqlx::query("select a_entry, b_entry, seed, winner, ticks, final_hash, clip_id from duels where id = $1")
                .bind(id)
                .fetch_optional(p)
                .await?
                .map(|r| DuelRow {
                    a_entry: r.get(0),
                    b_entry: r.get(1),
                    seed: r.get(2),
                    winner: r.get(3),
                    ticks: r.get(4),
                    final_hash: r.get(5),
                    clip_id: r.get(6),
                }),
            Store::Mem(m) => m.lock().unwrap().duels.get(id).cloned(),
        })
    }
}
