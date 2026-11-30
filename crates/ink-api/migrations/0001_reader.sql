-- Drawings are content-addressed by their canonical hash; recipes are
-- immutable and keyed by (hash, reader version). Old creatures are never
-- re-read when the Reader improves.

create table drawings (
    hash        bigint primary key,
    strokes     bytea not null,
    created_at  timestamptz not null default now()
);

create table recipes (
    hash            bigint not null references drawings (hash),
    reader_version  integer not null,
    recipe          bytea not null,
    recipe_json     jsonb not null,
    source          text not null,
    created_at      timestamptz not null default now(),
    primary key (hash, reader_version)
);

create table guardian_decisions (
    hash        bigint primary key references drawings (hash),
    verdict     text not null check (verdict in ('safe', 'review', 'block')),
    categories  text[] not null default '{}',
    reason      text not null default '',
    source      text not null,
    created_at  timestamptz not null default now()
);

-- Contested and uncertain drawings wait here for a person (apps/admin).
create table review_queue (
    id          bigserial primary key,
    hash        bigint not null references drawings (hash),
    reason      text not null,
    status      text not null default 'open' check (status in ('open', 'upheld', 'overturned')),
    created_at  timestamptz not null default now(),
    decided_at  timestamptz,
    decided_by  text
);
