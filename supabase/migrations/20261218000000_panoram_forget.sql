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
