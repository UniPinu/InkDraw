-- Identity: the door needs no account. A guest account is created silently
-- and upgraded later when there's a creature worth saving.
create table accounts (
    id            bigserial primary key,
    name          text not null,
    kind          text not null default 'guest' check (kind in ('guest', 'player')),
    created_at    timestamptz not null default now(),
    last_seen_at  timestamptz not null default now()
);

-- Refresh tokens are stored hashed and rotate on every use. Presenting a
-- rotated-out token again revokes its whole family (stolen-token defence).
create table refresh_tokens (
    id          bigserial primary key,
    account_id  bigint not null references accounts (id),
    token_hash  bytea not null unique,
    family      bigint not null,
    created_at  timestamptz not null default now(),
    expires_at  timestamptz not null,
    revoked_at  timestamptz
);
create index refresh_tokens_family on refresh_tokens (family);

-- The Lexicon: one row per species signature. The primary key makes
-- discovery an insert-if-absent, so exactly one player wins each.
create table species (
    signature      bigint primary key,
    name           text not null,
    kind           text not null,
    ink            text not null,
    marks          text not null default '',
    first_account  bigint references accounts (id),
    first_hash     bigint references drawings (hash),
    discovered_at  timestamptz not null default now(),
    sightings      bigint not null default 1
);
create index species_recent on species (discovered_at desc);

-- Ladder: Glicko-2 ratings and XP per ink, awarded only from results the
-- server simulated itself.
create table ratings (
    account_id  bigint primary key references accounts (id),
    rating      double precision not null default 1500,
    rd          double precision not null default 350,
    vol         double precision not null default 0.06,
    games       integer not null default 0,
    updated_at  timestamptz not null default now()
);

create table xp (
    account_id  bigint not null references accounts (id),
    ink         text not null,
    xp          bigint not null default 0,
    primary key (account_id, ink)
);

alter table duel_entries add column account_id bigint references accounts (id);
