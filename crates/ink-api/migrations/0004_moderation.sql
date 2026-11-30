-- People stay in the loop: player reports join the Guardian's review queue,
-- and every moderation decision is written to an append-only audit log.
alter table review_queue add column source text not null default 'guardian' check (source in ('guardian', 'report'));
alter table review_queue add column reporter bigint references accounts (id);
alter table review_queue add column note text not null default '';

create table audit_log (
    id      bigserial primary key,
    actor   text not null,
    action  text not null,
    target  text not null,
    detail  text not null default '',
    at      timestamptz not null default now()
);
