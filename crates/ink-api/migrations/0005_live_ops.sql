-- A PostgreSQL-backed job queue (one less system to run). Workers claim jobs
-- with FOR UPDATE SKIP LOCKED; a crashed worker's lock simply expires.
create table jobs (
    id            bigserial primary key,
    kind          text not null,
    payload       jsonb not null default '{}',
    run_at        timestamptz not null default now(),
    attempts      integer not null default 0,
    locked_until  timestamptz,
    done_at       timestamptz,
    error         text
);
create index jobs_due on jobs (run_at) where done_at is null;
create unique index jobs_one_pending_per_kind on jobs (kind) where done_at is null;

-- The Chronicler: facts first, then prose that cites them. Drafts wait for a
-- person to approve them.
create table chronicles (
    id          bigserial primary key,
    period      text not null,
    facts       jsonb not null,
    sentences   jsonb not null,
    source      text not null,
    status      text not null default 'draft' check (status in ('draft', 'approved', 'rejected')),
    decided_by  text,
    created_at  timestamptz not null default now()
);

-- Pages: the Director drafts a manifest; a person approves it before it
-- publishes. Players vote on its rule options; a balance change needs 70%.
create table pages (
    id          bigserial primary key,
    manifest    jsonb not null,
    status      text not null default 'draft' check (status in ('draft', 'approved', 'published', 'rejected')),
    decided_by  text,
    created_at  timestamptz not null default now(),
    published_at timestamptz
);

create table ballots (
    page_id     bigint not null references pages (id),
    account_id  bigint not null references accounts (id),
    option      text not null,
    cast_at     timestamptz not null default now(),
    primary key (page_id, account_id)
);

-- The Titan: one stroke per player per day, composited into the week's boss.
create table titan_strokes (
    day         date not null,
    account_id  bigint not null references accounts (id),
    stroke      bytea not null,
    primary key (day, account_id)
);

create table titans (
    id          bigserial primary key,
    week        text not null unique,
    hash        bigint not null references drawings (hash),
    contributors integer not null,
    created_at  timestamptz not null default now()
);
