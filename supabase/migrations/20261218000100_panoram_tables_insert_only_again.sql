-- The app's key may only add rows (and call panoram_forget). Some tables had picked up wider
-- grants since 20261216; row-level security already blocked reads, changes and deletes through
-- the API, but the grants themselves are taken back here.
do $$
declare t text;
begin
  foreach t in array array['panoram_events', 'panoram_updates', 'panoram_logs', 'panoram_lessons'] loop
    execute format('revoke all on public.%I from anon, authenticated', t);
    execute format('grant insert on public.%I to anon', t);
  end loop;
end $$;

-- New tables made later don't hand the app's key everything by default.
alter default privileges in schema public revoke all on tables from anon, authenticated;
