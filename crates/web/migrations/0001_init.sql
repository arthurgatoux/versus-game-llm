create table users (
    id uuid primary key,
    email text not null unique,
    password_hash text not null,
    created_at timestamptz not null default now()
);

create table api_keys (
    user_id uuid primary key references users on delete cascade,
    ciphertext bytea not null,
    created_at timestamptz not null default now()
);

create table games (
    id uuid primary key,
    user_id uuid not null references users on delete cascade,
    kind text not null check (kind in ('chess', 'draughts')),
    white text,
    black text,
    ranked boolean not null default false,
    pair_id uuid,
    opening_id int,
    opening_moves text[] not null default '{}',
    prompt_version text not null,
    settings jsonb not null,
    status text not null default 'pending'
        check (status in ('pending', 'running', 'finished', 'cancelled')),
    winner text check (winner in ('white', 'black')),
    reason text,
    created_at timestamptz not null default now(),
    check (white is not null or black is not null),
    check (not ranked or (white is not null and black is not null and white <> black and pair_id is not null))
);
create index games_user on games (user_id, created_at desc);
create index games_pair on games (pair_id) where ranked;

create table attempts (
    game_id uuid not null references games on delete cascade,
    seq int not null,
    ply int not null,
    side text not null check (side in ('white', 'black')),
    mv text,
    failure text,
    error text,
    message text,
    thoughts text,
    prompt_tokens bigint not null,
    completion_tokens bigint not null,
    cost double precision not null,
    latency_ms bigint not null,
    primary key (game_id, seq)
);

-- Défense en profondeur : aucun rôle autre que le propriétaire ne lit ces tables
-- (aucune policy). Le contrôle d'accès réel est fait par le serveur.
alter table users enable row level security;
alter table api_keys enable row level security;
alter table games enable row level security;
alter table attempts enable row level security;
