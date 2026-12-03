import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Path from "effect/Path";

const SYNCED_SKILL_PREFIX = "anthropic-skills";

export const isReservedSyncedSkillName = (name: string | undefined): boolean =>
  name?.toLowerCase() === SYNCED_SKILL_PREFIX ||
  name?.toLowerCase().startsWith(`${SYNCED_SKILL_PREFIX}:`) === true;

export const resolveClaudeSkillOverride = <T>(
  root: { readonly prefix?: string; readonly synced?: boolean },
  skillOverrides: ReadonlyMap<string, T>,
  name: string,
  directoryName: string,
): T | undefined =>
  !root.prefix
    ? skillOverrides.get(name)
    : root.synced
      ? (skillOverrides.get(name) ?? skillOverrides.get(directoryName))
      : undefined;

export const syncedSkillRootForBucket = Effect.fn("syncedSkillRootForBucket")(function* (
  configDirPath: string,
  bucket: string | undefined,
) {
  if (bucket === undefined) return [];
  const fileSystem = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const syncedPath = path.join(configDirPath, "skills", "synced");
  const hasBucketMarker = yield* fileSystem
    .exists(path.join(syncedPath, `.bucket-${bucket}`))
    .pipe(Effect.orElseSucceed(() => false));
  if (!hasBucketMarker) return [];
  return [
    {
      directory: path.join(syncedPath, bucket),
      scope: "user" as const,
      prefix: SYNCED_SKILL_PREFIX,
      synced: true,
    },
  ];
});
