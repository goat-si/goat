/** An empty base is automatic: the project's default branch, else `main` or `master`. */
export function scheduledTaskWorktreeBaseRef(
  baseRef: string,
  refs: ReadonlyArray<{ name: string; isDefault: boolean }>,
): string {
  const picked = baseRef.trim();
  if (picked) return picked;
  const defaultRef = refs.find((ref) => ref.isDefault);
  if (defaultRef) return defaultRef.name;
  for (const name of ["main", "master"]) {
    const match = refs.find((ref) => ref.name === name || ref.name === `origin/${name}`);
    if (match) return match.name;
  }
  return "main";
}
