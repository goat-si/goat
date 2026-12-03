// OpenCode 2.x (`@opencode/schema` Config.Info) defines `skills` as `string[]`,
// unlike OpenCode 1.x which used `skills: { paths: string[] }`.
export function resolveOpenCode2ConfigContent(
  inputEnvironment: Readonly<Record<string, string | undefined>> | undefined,
  inheritedEnvironment: Readonly<Record<string, string | undefined>> = process.env,
  skillDirs?: ReadonlyArray<string>,
): string {
  const base = inputEnvironment?.OPENCODE_CONFIG_CONTENT ?? inheritedEnvironment.OPENCODE_CONFIG_CONTENT ?? "{}";
  const extraPaths = (skillDirs ?? []).map((dir) => dir.trim()).filter((dir) => dir.length > 0);
  if (extraPaths.length === 0) return base;
  let parsed: unknown;
  try {
    parsed = JSON.parse(base);
  } catch {
    return base;
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
    return base;
  }
  const config = parsed as Record<string, unknown>;
  if (config.skills !== undefined && !Array.isArray(config.skills)) {
    return base;
  }
  const existingPaths = Array.isArray(config.skills)
    ? config.skills.filter((entry): entry is string => typeof entry === "string" && entry.trim().length > 0)
    : [];
  const seen = new Set<string>(existingPaths);
  const merged = [...existingPaths];
  for (const dir of extraPaths) {
    if (seen.has(dir)) continue;
    seen.add(dir);
    merged.push(dir);
  }
  return JSON.stringify({
    ...config,
    skills: merged,
  });
}
