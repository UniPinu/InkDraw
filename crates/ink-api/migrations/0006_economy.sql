-- The economy. Every change to a wallet is also a row in the ledger, so the
-- sum of all wallets always equals the sum of the ledger (spike S8).

create table wallets (
    account_id  bigint not null references accounts (id),
    ink         text not null check (ink in ('graphite', 'red', 'blue', 'green', 'white')),
    micro       bigint not null default 0 check (micro >= 0),
    primary key (account_id, ink)
);

create table ledger (
    id          bigserial primary key,
    account_id  bigint not null references accounts (id),
    ink         text not null,
    delta       bigint not null,
    reason      text not null,
    ref         text not null default '',
    at          timestamptz not null default now()
);
create index ledger_account on ledger (account_id, at desc);

-- The Studio: kept creatures produce their ink while the player is away.
-- Nothing ticks: growth is computed at login from elapsed time, capped.
create table studios (
    account_id      bigint primary key references accounts (id),
    collected_at    timestamptz not null default now()
);

create table kept_creatures (
    id          bigserial primary key,
    account_id  bigint not null references accounts (id),
    hash        bigint not null references drawings (hash),
    species     text not null,
    ink         text not null,
    kept_at     timestamptz not null default now(),
    released_at timestamptz,
    unique (account_id, hash)
);

-- The Market: one order book per coloured ink, priced in graphite.
create table orders (
    id          bigserial primary key,
    account_id  bigint not null references accounts (id),
    ink         text not null check (ink in ('red', 'blue', 'green', 'white')),
    side        text not null check (side in ('buy', 'sell')),
    price       bigint not null check (price > 0),          -- graphite micro per whole ink
    qty         bigint not null check (qty > 0),            -- micro-ink originally ordered
    remaining   bigint not null check (remaining >= 0),
    status      text not null default 'open' check (status in ('open', 'filled', 'cancelled')),
    created_at  timestamptz not null default now()
);
create index orders_book on orders (ink, side, status, price, id);

create table trades (
    id          bigserial primary key,
    ink         text not null,
    buy_order   bigint not null references orders (id),
    sell_order  bigint not null references orders (id),
    price       bigint not null,
    qty         bigint not null,
    at          timestamptz not null default now()
);
