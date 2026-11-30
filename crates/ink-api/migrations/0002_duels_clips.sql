-- Clips: a 15-second window of a recorded input log. The phone replays it in
-- WASM; nothing is rendered on the server.
create table clips (
    id          text primary key,
    log         bytea not null,
    start_tick  integer not null,
    end_tick    integer not null,
    mode        text not null check (mode in ('page', 'arena')),
    created_at  timestamptz not null default now()
);

-- Every fighter sent to the arena; later players are matched against them.
create table duel_entries (
    id          bigserial primary key,
    hash        bigint not null references drawings (hash),
    name        text not null default '',
    player      text,
    created_at  timestamptz not null default now()
);

-- A duel's verdict comes from the server's own simulation.
create table duels (
    id          text primary key,
    a_entry     bigint not null references duel_entries (id),
    b_entry     bigint references duel_entries (id),
    seed        bigint not null,
    winner      smallint,
    ticks       integer not null,
    final_hash  bigint not null,
    clip_id     text references clips (id),
    created_at  timestamptz not null default now()
);
