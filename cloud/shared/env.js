// Secrets being renamed to WRITING.md section 6's names (the list is projord-ops' keys.json):
// the new name's value, else the old name's, until the old one is retired. Empty counts as unset.
export function envFirst(env, name, oldName) {
  const value = env?.[name];
  return value !== undefined && value !== null && value !== "" ? value : env?.[oldName];
}
