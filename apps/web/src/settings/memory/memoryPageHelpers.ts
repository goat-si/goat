// Pure state, focus-trap, and prompt-fallback helpers for Settings > Memory.
import {
  memoryEffectivePrompt,
  memoryReadFile,
  type MemoryClientLike,
  type MemoryDreamModelConfig,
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
import type { WebTranslationKey } from "../../i18n/index.ts";
import { buildFallbackEffectivePromptPreview } from "./memoryViewModel.ts";

const DREAM_STAGE_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  collect: "settings.memory.config.dreamStage.collect",
  consolidate: "settings.memory.config.dreamStage.consolidate",
  gate: "settings.memory.config.dreamStage.gate",
  commit: "settings.memory.config.dreamStage.commit",
};

export function dreamStageLabel(
  stage: string,
  t: (key: WebTranslationKey) => string,
): string {
  const key = DREAM_STAGE_KEYS[stage.trim().toLowerCase()];
  return key ? t(key) : stage;
}

/**
 * Transient optimistic overrides keyed to the exact `status.updatedAt` snapshot
 * they were issued against. Any subsequent live `memory_status` push automatically
 * supersedes these overrides so live progress, ready states, and errors are never hidden.
 */
export interface LocalDetailOverrides {
  readonly statusUpdatedAt?: string | undefined;
  readonly episodicRetention?: MemoryEpisodicRetention | undefined;
  readonly dreamEnabled?: boolean | undefined;
  readonly dreamRequireL1Approval?: boolean | undefined;
  readonly dreamModel?: MemoryDreamModelConfig | undefined;
  readonly semanticEnabled?: boolean | undefined;
  readonly semantic?: MemorySemanticStatus | undefined;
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
      role: bot.role,
      excludeSharedMemory:
        overrides[bot.botId] !== undefined
          ? overrides[bot.botId] === true
          : readBotExcludeShared(bot),
    }));
}

export function mergeDetailWithOverrides(
  statusUpdatedAt: string,
  base: MemoryStatusDetail,
  overrides: LocalDetailOverrides,
): MemoryStatusDetail {
  if (!base.hasV2Fields || overrides.statusUpdatedAt !== statusUpdatedAt) {
    return base;
  }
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
    dreamModel: overrides.dreamModel ?? base.dreamModel,
    semantic,
  };
}

const FOCUSABLE_SELECTOR = [
  "button:not([disabled])",
  "input:not([disabled])",
  "select:not([disabled])",
  "textarea:not([disabled])",
  "a[href]",
  '[tabindex]:not([tabindex="-1"])',
].join(",");

/**
 * Moves keyboard focus into a modal/drawer container, traps Tab navigation inside it,
 * and restores focus to the previously focused element on cleanup.
 */
export function attachModalFocusTrap(container: HTMLElement): () => void {
  const previousFocus =
    typeof document !== "undefined" && document.activeElement instanceof HTMLElement
      ? document.activeElement
      : null;

  const getFocusables = (): HTMLElement[] =>
    Array.from(container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)).filter(
      (el) => el.tabIndex >= 0,
    );

  const initialTarget = getFocusables()[0] ?? container;
  initialTarget.focus();

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key !== "Tab") return;
    const focusables = getFocusables();
    if (focusables.length === 0) {
      event.preventDefault();
      container.focus();
      return;
    }
    const first = focusables[0];
    const last = focusables[focusables.length - 1];
    if (!first || !last) return;
    const active = document.activeElement;
    if (event.shiftKey) {
      if (active === first || !container.contains(active)) {
        event.preventDefault();
        last.focus();
      }
    } else if (active === last || !container.contains(active)) {
      event.preventDefault();
      first.focus();
    }
  };

  container.addEventListener("keydown", onKeyDown);
  return () => {
    container.removeEventListener("keydown", onKeyDown);
    if (previousFocus && previousFocus.isConnected) {
      previousFocus.focus();
    }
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
