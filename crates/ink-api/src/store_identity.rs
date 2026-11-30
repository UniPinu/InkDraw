//! Store methods for identity, the Lexicon and the ladder.

use sqlx::Row;

use crate::glicko::Rating;
use crate::store::{key, Store};

#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub id: i64,
    pub name: String,
    pub kind: String,
}

#[derive(Clone, Debug)]
pub struct RefreshRow {
    pub id: i64,
    pub account_id: i64,
    pub family: i64,
    pub revoked: bool,
    pub expired: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Species {
    pub signature: u64,
    pub name: String,
    pub kind: String,
    pub ink: String,
    pub marks: String,
    pub first_account: Option<i64>,
    pub first_name: Option<String>,
    pub sightings: i64,
    pub discovered_at: String,
}

#[derive(Default)]
pub struct MemIdentity {
    accounts: Vec<Account>,
    refresh: Vec<(RefreshRow, Vec<u8>, i64)>, // row, token hash, expires (unix s)
    species: Vec<Species>,
    ratings: std::collections::BTreeMap<i64, (Rating, i32)>,
    xp: std::collections::BTreeMap<(i64, String), i64>,
}

fn now_s() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

impl Store {
    pub async fn create_account(&self, name: &str) -> anyhow::Result<Account> {
        Ok(match self {
            Store::Pg(p) => {
                let id: i64 = sqlx::query("insert into accounts (name) values ($1) returning id").bind(name).fetch_one(p).await?.get(0);
                Account { id, name: name.into(), kind: "guest".into() }
            }
            Store::Mem(m) => {
                let mut m = m.lock().unwrap();
                let a = Account { id: m.identity.accounts.len() as i64 + 1, name: name.into(), kind: "guest".into() };
                m.identity.accounts.push(a.clone());
                a
            }
        })
    }

    pub async fn get_account(&self, id: i64) -> anyhow::Result<Option<Account>> {
        Ok(match self {
            Store::Pg(p) => sqlx::query("update accounts set last_seen_at = now() where id = $1 returning id, name, kind")
                .bind(id)
                .fetch_optional(p)
                .await?
                .map(|r| Account { id: r.get(0), name: r.get(1), kind: r.get(2) }),
            Store::Mem(m) => m.lock().unwrap().identity.accounts.iter().find(|a| a.id == id).cloned(),
        })
    }

    pub async fn rename_account(&self, id: i64, name: &str) -> anyhow::Result<()> {
        match self {
            Store::Pg(p) => {
                sqlx::query("update accounts set name = $2 where id = $1").bind(id).bind(name).execute(p).await?;
            }
            Store::Mem(m) => {
                if let Some(a) = m.lock().unwrap().identity.accounts.iter_mut().find(|a| a.id == id) {
                    a.name = name.into();
                }
            }
        }
        Ok(())
    }

    pub async fn insert_refresh(&self, account: i64, hash: &[u8], family: Option<i64>, ttl_s: i64) -> anyhow::Result<i64> {
        Ok(match self {
            Store::Pg(p) => {
                let id: i64 = sqlx::query(
                    "insert into refresh_tokens (account_id, token_hash, family, expires_at) \
                     values ($1, $2, coalesce($3, currval('refresh_tokens_id_seq')), now() + make_interval(secs => $4)) returning id",
                )
                .bind(account)
                .bind(hash)
                .bind(family)
                .bind(ttl_s as f64)
                .fetch_one(p)
                .await?
                .get(0);
                id
            }
            Store::Mem(m) => {
                let mut m = m.lock().unwrap();
                let id = m.identity.refresh.len() as i64 + 1;
                let row = RefreshRow { id, account_id: account, family: family.unwrap_or(id), revoked: false, expired: false };
                m.identity.refresh.push((row, hash.to_vec(), now_s() + ttl_s));
                id
            }
        })
    }

    pub async fn find_refresh(&self, hash: &[u8]) -> anyhow::Result<Option<RefreshRow>> {
        Ok(match self {
            Store::Pg(p) => sqlx::query(
                "select id, account_id, family, revoked_at is not null, expires_at < now() from refresh_tokens where token_hash = $1",
            )
            .bind(hash)
            .fetch_optional(p)
            .await?
            .map(|r| RefreshRow { id: r.get(0), account_id: r.get(1), family: r.get(2), revoked: r.get(3), expired: r.get(4) }),
            Store::Mem(m) => m.lock().unwrap().identity.refresh.iter().find(|r| r.1 == hash).map(|(r, _, exp)| RefreshRow { expired: *exp < now_s(), ..r.clone() }),
        })
    }

    pub async fn revoke_refresh(&self, id: i64) -> anyhow::Result<()> {
        match self {
            Store::Pg(p) => {
                sqlx::query("update refresh_tokens set revoked_at = now() where id = $1 and revoked_at is null").bind(id).execute(p).await?;
            }
            Store::Mem(m) => {
                for r in m.lock().unwrap().identity.refresh.iter_mut().filter(|r| r.0.id == id) {
                    r.0.revoked = true;
                }
            }
        }
        Ok(())
    }

    pub async fn revoke_family(&self, family: i64) -> anyhow::Result<()> {
        match self {
            Store::Pg(p) => {
                sqlx::query("update refresh_tokens set revoked_at = now() where family = $1 and revoked_at is null").bind(family).execute(p).await?;
            }
            Store::Mem(m) => {
                for r in m.lock().unwrap().identity.refresh.iter_mut().filter(|r| r.0.family == family) {
                    r.0.revoked = true;
                }
            }
        }
        Ok(())
    }

    /// Insert-if-absent on the species signature: returns (first discovery?, the row).
    pub async fn discover(&self, s: &Species, hash: u64) -> anyhow::Result<(bool, Species)> {
        match self {
            Store::Pg(p) => {
                let mut tx = p.begin().await?;
                let inserted = sqlx::query(
                    "insert into species (signature, name, kind, ink, marks, first_account, first_hash) values ($1, $2, $3, $4, $5, $6, $7) \
                     on conflict (signature) do nothing",
                )
                .bind(key(s.signature))
                .bind(&s.name)
                .bind(&s.kind)
                .bind(&s.ink)
                .bind(&s.marks)
                .bind(s.first_account)
                .bind(key(hash))
                .execute(&mut *tx)
                .await?
                .rows_affected()
                    == 1;
                if !inserted {
                    sqlx::query("update species set sightings = sightings + 1 where signature = $1").bind(key(s.signature)).execute(&mut *tx).await?;
                }
                tx.commit().await?;
                Ok((inserted, self.get_species(s.signature).await?.expect("species row")))
            }
            Store::Mem(m) => {
                let mut m = m.lock().unwrap();
                let names: Vec<(i64, String)> = m.identity.accounts.iter().map(|a| (a.id, a.name.clone())).collect();
                let list = &mut m.identity.species;
                if let Some(row) = list.iter_mut().find(|x| x.signature == s.signature) {
                    row.sightings += 1;
                    return Ok((false, row.clone()));
                }
                let mut row = s.clone();
                row.first_name = s.first_account.and_then(|a| names.iter().find(|n| n.0 == a).map(|n| n.1.clone()));
                row.sightings = 1;
                row.discovered_at = now_s().to_string();
                list.push(row.clone());
                Ok((true, row))
            }
        }
    }

    pub async fn get_species(&self, signature: u64) -> anyhow::Result<Option<Species>> {
        Ok(self.species_query(Some(signature), None, 1).await?.into_iter().next())
    }

    /// Recent discoveries (all, or one account's first discoveries).
    pub async fn recent_species(&self, account: Option<i64>, limit: i64) -> anyhow::Result<Vec<Species>> {
        self.species_query(None, account, limit).await
    }

    async fn species_query(&self, signature: Option<u64>, account: Option<i64>, limit: i64) -> anyhow::Result<Vec<Species>> {
        Ok(match self {
            Store::Pg(p) => sqlx::query(
                "select s.signature, s.name, s.kind, s.ink, s.marks, s.first_account, a.name, s.sightings, \
                 to_char(s.discovered_at at time zone 'utc', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') \
                 from species s left join accounts a on a.id = s.first_account \
                 where ($1::bigint is null or s.signature = $1) and ($2::bigint is null or s.first_account = $2) \
                 order by s.discovered_at desc limit $3",
            )
            .bind(signature.map(key))
            .bind(account)
            .bind(limit)
            .fetch_all(p)
            .await?
            .into_iter()
            .map(|r| Species {
                signature: r.get::<i64, _>(0) as u64,
                name: r.get(1),
                kind: r.get(2),
                ink: r.get(3),
                marks: r.get(4),
                first_account: r.get(5),
                first_name: r.get(6),
                sightings: r.get(7),
                discovered_at: r.get(8),
            })
            .collect(),
            Store::Mem(m) => m
                .lock()
                .unwrap()
                .identity
                .species
                .iter()
                .rev()
                .filter(|s| signature.is_none_or(|x| x == s.signature) && account.is_none_or(|a| s.first_account == Some(a)))
                .take(limit as usize)
                .cloned()
                .collect(),
        })
    }

    pub async fn get_rating(&self, account: i64) -> anyhow::Result<(Rating, i32)> {
        Ok(match self {
            Store::Pg(p) => sqlx::query("select rating, rd, vol, games from ratings where account_id = $1")
                .bind(account)
                .fetch_optional(p)
                .await?
                .map(|r| (Rating { rating: r.get(0), rd: r.get(1), vol: r.get(2) }, r.get(3)))
                .unwrap_or((Rating::default(), 0)),
            Store::Mem(m) => m.lock().unwrap().identity.ratings.get(&account).copied().unwrap_or((Rating::default(), 0)),
        })
    }

    pub async fn put_rating(&self, account: i64, r: Rating, games: i32) -> anyhow::Result<()> {
        match self {
            Store::Pg(p) => {
                sqlx::query(
                    "insert into ratings (account_id, rating, rd, vol, games) values ($1, $2, $3, $4, $5) \
                     on conflict (account_id) do update set rating = $2, rd = $3, vol = $4, games = $5, updated_at = now()",
                )
                .bind(account)
                .bind(r.rating)
                .bind(r.rd)
                .bind(r.vol)
                .bind(games)
                .execute(p)
                .await?;
            }
            Store::Mem(m) => {
                m.lock().unwrap().identity.ratings.insert(account, (r, games));
            }
        }
        Ok(())
    }

    pub async fn add_xp(&self, account: i64, ink: &str, xp: i64) -> anyhow::Result<()> {
        match self {
            Store::Pg(p) => {
                sqlx::query("insert into xp (account_id, ink, xp) values ($1, $2, $3) on conflict (account_id, ink) do update set xp = xp.xp + $3")
                    .bind(account)
                    .bind(ink)
                    .bind(xp)
                    .execute(p)
                    .await?;
            }
            Store::Mem(m) => {
                *m.lock().unwrap().identity.xp.entry((account, ink.to_string())).or_insert(0) += xp;
            }
        }
        Ok(())
    }

    pub async fn get_xp(&self, account: i64) -> anyhow::Result<Vec<(String, i64)>> {
        Ok(match self {
            Store::Pg(p) => sqlx::query("select ink, xp from xp where account_id = $1 order by ink")
                .bind(account)
                .fetch_all(p)
                .await?
                .into_iter()
                .map(|r| (r.get(0), r.get(1)))
                .collect(),
            Store::Mem(m) => m.lock().unwrap().identity.xp.iter().filter(|((a, _), _)| *a == account).map(|((_, i), x)| (i.clone(), *x)).collect(),
        })
    }

    pub async fn set_entry_account(&self, entry: i64, account: i64) -> anyhow::Result<()> {
        if let Store::Pg(p) = self {
            sqlx::query("update duel_entries set account_id = $2 where id = $1").bind(entry).bind(account).execute(p).await?;
        } else if let Store::Mem(m) = self {
            m.lock().unwrap().entry_accounts.insert(entry, account);
        }
        Ok(())
    }

    pub async fn entry_account(&self, entry: i64) -> anyhow::Result<Option<i64>> {
        Ok(match self {
            Store::Pg(p) => sqlx::query("select account_id from duel_entries where id = $1").bind(entry).fetch_optional(p).await?.and_then(|r| r.get(0)),
            Store::Mem(m) => m.lock().unwrap().entry_accounts.get(&entry).copied(),
        })
    }
}
