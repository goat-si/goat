// Lifted from provider-opencode/src/server/openCodeConfigContent.ts:1-10 at 916b5ccc1b2,
// extended to merge host-resolved `skills.paths` (OpenCode 1.x Config.skills.paths).
export function resolveOpenCodeConfigContent(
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
  const existingSkills =
    typeof config.skills === "object" && config.skills !== null && !Array.isArray(config.skills)
      ? (config.skills as Record<string, unknown>)
      : {};
  const existingPaths = Array.isArray(existingSkills.paths)
    ? existingSkills.paths.filter((entry): entry is string => typeof entry === "string" && entry.trim().length > 0)
    : [];
  const seen = new Set<string>(existingPaths);
  const mergedPaths = [...existingPaths];
  for (const dir of extraPaths) {
    if (seen.has(dir)) continue;
    seen.add(dir);
    mergedPaths.push(dir);
  }
  return JSON.stringify({
    ...config,
    skills: {
      ...existingSkills,
      paths: mergedPaths,
    },
  });
}
