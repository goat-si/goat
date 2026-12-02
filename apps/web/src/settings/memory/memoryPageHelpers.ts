// Pure state & prompt-fallback helpers for Settings > Memory.
import {
  memoryEffectivePrompt,
  memoryReadFile,
  type MemoryClientLike,
  type MemoryEffectivePromptPreview,
  type MemoryEpisodicRetention,
  type MemoryFileDocument,
  type MemoryFileEntry,
  type MemorySemanticStatus,
  type MemoryStatusDetail,
} from "../../host/memory.ts";
import type { Transport } from "../../host/transport.ts";
import type { BotProfile } from "../../host/wire.ts";
import type { MemoryConfigureBotItem } from "./MemoryConfigureTab.tsx";
import { buildFallbackEffectivePromptPreview } from "./memoryViewModel.ts";

export interface LocalDetailOverrides {
  readonly episodicRetention?: MemoryEpisodicRetention | undefined;
  readonly dreamEnabled?: boolean | undefined;
  readonly dreamRequireL1Approval?: boolean | undefined;
  readonly semanticEnabled?: boolean | undefined;
  readonly semantic?: MemorySemanticStatus | undefined;
  readonly dreamStage?: string | null | undefined;
}

export function folderPrefixForPath(path: string): string | null {
  const slashIndex = path.indexOf("/");
  if (slashIndex <= 0) return null;
  return path.slice(0, slashIndex + 1);
}

export function chooseInitialFile(
  files: readonly MemoryFileEntry[],
  current: string | null,
): string | null {
  if (current !== null && files.some((entry) => entry.path === current)) {
    return current;
  }
  const userFile = files.find((entry) => entry.path === "USER.md");
  if (userFile) return userFile.path;
  return files[0]?.path ?? null;
}

export function readBotExcludeShared(bot: BotProfile): boolean {
  const extended = bot as BotProfile & {
    readonly excludeSharedMemory?: unknown;
    readonly exclude_shared_memory?: unknown;
  };
  if (typeof extended.excludeSharedMemory === "boolean") return extended.excludeSharedMemory;
  if (typeof extended.exclude_shared_memory === "boolean") return extended.exclude_shared_memory;
  return false;
}

export function deriveBotsList(
  botsRecord: Readonly<Record<string, BotProfile>>,
  overrides: Readonly<Record<string, boolean>>,
): readonly MemoryConfigureBotItem[] {
  return Object.values(botsRecord)
    .filter((bot) => !bot.archivedAt)
    .sort((a, b) => a.name.localeCompare(b.name))
    .map((bot) => ({
      botId: bot.botId,
      name: bot.name,
      ...(bot.purpose ? { purpose: bot.purpose } : {}),
      excludeSharedMemory:
        overrides[bot.botId] !== undefined
          ? overrides[bot.botId] === true
          : readBotExcludeShared(bot),
    }));
}

export function mergeDetailWithOverrides(
  base: MemoryStatusDetail,
  overrides: LocalDetailOverrides,
): MemoryStatusDetail {
  const semanticBase = overrides.semantic ?? base.semantic;
  const semantic: MemorySemanticStatus =
    overrides.semanticEnabled !== undefined
      ? {
          ...semanticBase,
          enabled: overrides.semanticEnabled,
          state: overrides.semanticEnabled
            ? semanticBase.state === "disabled"
              ? "fallback_fts_only"
              : semanticBase.state
            : "disabled",
        }
      : semanticBase;
  return {
    ...base,
    episodicRetention: overrides.episodicRetention ?? base.episodicRetention,
    dreamEnabled: overrides.dreamEnabled ?? base.dreamEnabled,
    dreamRequireL1Approval: overrides.dreamRequireL1Approval ?? base.dreamRequireL1Approval,
    dreamStage: overrides.dreamStage !== undefined ? overrides.dreamStage : base.dreamStage,
    semantic,
  };
}

export async function fetchEffectivePromptWithFallback(args: {
  readonly client: MemoryClientLike;
  readonly transport: Transport | null;
  readonly botId: string | null;
  readonly files: readonly MemoryFileEntry[];
  readonly activeFile: MemoryFileDocument | null;
  readonly bots: readonly MemoryConfigureBotItem[];
}): Promise<
  | { readonly ok: true; readonly preview: MemoryEffectivePromptPreview }
  | { readonly ok: false; readonly message: string }
> {
  const outcome = await memoryEffectivePrompt(args.client, { botId: args.botId }, args.transport);
  if (outcome.ok) return { ok: true, preview: outcome.value };
  if (outcome.kind !== "unavailable") return { ok: false, message: outcome.message };

  const docsByPath: Record<string, MemoryFileDocument> = {};
  if (args.activeFile) docsByPath[args.activeFile.path] = args.activeFile;
  const candidatePaths = [
    "USER.md",
    "MEMORY.md",
    "TAXONOMY.md",
    ...(args.botId ? [`bots/${args.botId}/MEMORY.md`] : []),
  ].filter((path) => !docsByPath[path] && args.files.some((entry) => entry.path === path));

  await Promise.all(
    candidatePaths.map(async (path) => {
      const read = await memoryReadFile(args.client, { path, includeHistory: false }, args.transport);
      if (read.ok) docsByPath[path] = read.value;
    }),
  );

  const targetBot = args.botId
    ? args.bots.find((item) => item.botId === args.botId) ?? {
        botId: args.botId,
        excludeSharedMemory: false,
      }
    : null;
  return {
    ok: true,
    preview: buildFallbackEffectivePromptPreview(args.files, docsByPath, targetBot),
  };
}
