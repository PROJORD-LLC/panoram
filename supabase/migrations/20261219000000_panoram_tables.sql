-- Panoram moves to its own project in Projord's paid org: `panoram` (asjkxwosqbjttagtycwv).
-- Everything before this file was applied to the old project in the free org
-- (tuyfiqsyndamkxosggzh); this one file sets up the same tables, checks, indexes, policies,
-- trigger and functions in the new project, plus panoram_starts (anonymous copy counts).
-- Applied 2026-12-19. Older copies of Panoram (before 0.4.3) still send to the old project,
-- whose tables stay until nobody runs those versions; then copy their rows here and drop them.
--
-- The app sends with the publishable key as anon, which may only INSERT (and call
-- panoram_forget); nobody can read anything back through the API.

create table public.panoram_events (
  id bigint generated always as identity primary key,
  created_at timestamptz not null default now(),
  install_id uuid not null,
  session_id uuid not null,
  app_version text not null check (length(app_version) <= 32),
  os text not null check (length(os) <= 32),
  provider text check (length(provider) <= 32),
  agent_model text check (length(agent_model) <= 100),
  router_model text check (length(router_model) <= 100),
  kind text not null check (kind = any (array['session_start', 'utterance', 'task'])),
  route text check (length(route) <= 32),
  outcome text check (length(outcome) <= 32),
  text text check (length(text) <= 2000),
  detail text check (length(detail) <= 4000),
  duration_ms integer check (duration_ms >= 0 and duration_ms <= 86400000),
  actions integer check (actions >= 0 and actions <= 10000),
  failed_actions integer check (failed_actions >= 0 and failed_actions <= 10000)
);
comment on table public.panoram_events is 'Opt-in Panoram desktop app usage events. Sent anonymously by the app with the publishable key: insert-only for anon, nobody can read through the API. kind=utterance: what the user said (text) and how it was routed (route: stop, fast, follow_up, command, ignore, router_error). kind=task: one command run (text=request, outcome: done, error, stopped, interrupted, too_many_steps; detail=reply or error).';
create index panoram_events_created_at on public.panoram_events (created_at desc);
create index panoram_events_session on public.panoram_events (session_id, created_at);

create table public.panoram_updates (
  id bigint generated always as identity primary key,
  created_at timestamptz not null default now(),
  from_version text not null check (char_length(from_version) <= 32),
  to_version text not null check (char_length(to_version) <= 32),
  os text not null check (char_length(os) <= 16)
);
comment on table public.panoram_updates is 'One row per in-app update from one Panoram version to another. Insert-only for anon.';
create index panoram_updates_created_at on public.panoram_updates (created_at);

create table public.panoram_starts (
  id bigint generated always as identity primary key,
  created_at timestamptz not null default now(),
  kind text not null check (kind in ('install', 'day')),
  app_version text not null check (char_length(app_version) <= 32),
  os text not null check (char_length(os) <= 16)
);
comment on table public.panoram_starts is 'Anonymous Panoram copy counts: kind=install once per copy, kind=day once per copy per UTC day it is open. No ID. Insert-only for anon.';
create index panoram_starts_created_at on public.panoram_starts (created_at);

create table public.panoram_logs (
  id bigint generated always as identity primary key,
  created_at timestamptz not null default now(),
  install_id text not null check (char_length(install_id) <= 64),
  log_file text not null check (char_length(log_file) <= 64),
  part integer not null default 0 check (part >= 0),
  reason text not null check (reason = any (array['sent', 'dev'])),
  app_version text check (char_length(app_version) <= 32),
  os text check (char_length(os) <= 16),
  body text not null check (char_length(body) <= 1100000)
);
comment on table public.panoram_logs is 'Panoram session logs: sent by the user from Settings > Send log, or (dev) uploaded automatically by a developer''s own copy.';
create index panoram_logs_install_idx on public.panoram_logs (install_id, created_at);

-- ── Lessons ─────────────────────────────────────────────────────────────────
create table public.panoram_lessons (
  id bigint generated always as identity primary key,
  created_at timestamptz not null default now(),
  install_id text not null check (char_length(install_id) between 1 and 64),
  app text not null check (char_length(app) between 1 and 64),
  lesson text not null check (char_length(lesson) between 1 and 400),
  source text not null check (source = any (array['correction', 'retry'])),
  app_version text check (char_length(app_version) <= 32),
  os text check (char_length(os) <= 16)
);
comment on table public.panoram_lessons is 'Lessons installs learned about an app (opt-in, or a developer copy). Ones many installs learn are reviewed into built-in notes. Insert-only for anon, at most 50 per install per day.';
create index panoram_lessons_install_time on public.panoram_lessons (install_id, created_at);
create index panoram_lessons_app on public.panoram_lessons (app);

create function public.panoram_lessons_rate_cap()
returns trigger
language plpgsql
security definer
set search_path = ''
as $$
begin
  if (select count(*) from public.panoram_lessons
      where install_id = new.install_id and created_at > now() - interval '1 day') >= 50 then
    raise exception 'too many lessons from this install today';
  end if;
  return new;
end $$;
revoke execute on function public.panoram_lessons_rate_cap() from public, anon, authenticated;

create trigger panoram_lessons_rate_cap
  before insert on public.panoram_lessons
  for each row execute function public.panoram_lessons_rate_cap();

do $$
declare t text;
begin
  foreach t in array array['panoram_events', 'panoram_updates', 'panoram_starts', 'panoram_logs', 'panoram_lessons'] loop
    execute format('alter table public.%I enable row level security', t);
    execute format('revoke all on public.%I from anon, authenticated', t);
    execute format('grant insert on public.%I to anon', t);
    execute format('grant all on public.%I to service_role', t);
  end loop;
end $$;

create policy "app inserts usage events" on public.panoram_events for insert to anon with check (true);
create policy "app counts updates" on public.panoram_updates for insert to anon with check (true);
create policy "app counts starts" on public.panoram_starts for insert to anon with check (true);
create policy "app sends logs" on public.panoram_logs for insert to anon with check (true);
create policy "app sends lessons" on public.panoram_lessons for insert to anon with check (true);

-- "Delete my data" in Panoram's settings: deletes everything one install sent (usage events,
-- logs it sent, lessons). The install id is a random UUID only that copy of Panoram knows.
create function public.panoram_forget(p_install_id uuid)
returns integer
language plpgsql
security definer
set search_path = ''
as $$
declare
  total integer := 0;
  n integer;
begin
  delete from public.panoram_events where install_id = p_install_id;
  get diagnostics n = row_count;
  total := total + n;
  delete from public.panoram_logs where install_id = p_install_id::text;
  get diagnostics n = row_count;
  total := total + n;
  delete from public.panoram_lessons where install_id = p_install_id::text;
  get diagnostics n = row_count;
  total := total + n;
  return total;
end $$;

revoke execute on function public.panoram_forget(uuid) from public, authenticated;
grant execute on function public.panoram_forget(uuid) to anon;

-- New tables made later don't hand the app's key everything by default.
alter default privileges in schema public revoke all on tables from anon, authenticated;
