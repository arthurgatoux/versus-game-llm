alter table games drop constraint games_kind_check;
alter table games add constraint games_kind_check check (kind in ('chess', 'draughts', 'connect4', 'kuhn'));
