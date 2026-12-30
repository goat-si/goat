// Live mirroring action-verb localization & per-run active model resolution for <AgentCursor />.
// Zero useEffect hooks: subscribes reactively to HostClient via useSyncExternalStore.
import type { AgentCursorAction } from "@goat2/contracts-rs";
import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { useSyncExternalStore } from "react";
import type { HostClient } from "../host/client.ts";
import { findThreadCard } from "../host/threadIdentity.ts";
import type { LogLine } from "../host/wire.ts";
import type { WebTranslationKey } from "../i18n/index.ts";

const noopSubscribe = () => () => undefined;
const MAX_MODEL_LABEL_CHARS = 24;
const confirmedRunModelCache = new WeakMap<HostClient, Map<string, string>>();

const ACTION_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  looking: "browser.cursorAction.looking",
  clicking: "browser.cursorAction.clicking",
  typing: "browser.cursorAction.typing",
  scrolling: "browser.cursorAction.scrolling",
  swiping: "browser.cursorAction.swiping",
  navigating: "browser.cursorAction.navigating",
};

/** Maps a host `AgentCursorAction` to its web translation key (forward-tolerant: unknown verbs return null). */
export function agentCursorActionKey(action: AgentCursorAction | string | null | undefined): WebTranslationKey | null {
  if (typeof action !== "string") return null;
  return ACTION_KEYS[action] ?? null;
}

/** Strips provider namespace prefixes (`anthropic/claude-opus-5-5` -> `claude-opus-5-5`) and bounds length. */
export function formatCursorModelLabel(rawModel: string | null | undefined): string | null {
  if (typeof rawModel !== "string") return null;
  const trimmed = rawModel.trim();
  if (trimmed.length === 0) return null;
  const slash = trimmed.lastIndexOf("/");
  const base = slash >= 0 && slash + 1 < trimmed.length ? trimmed.slice(slash + 1).trim() : trimmed;
  if (base.length === 0) return null;
  const chars = [...base];
  if (chars.length <= MAX_MODEL_LABEL_CHARS) return base;
  return `${chars.slice(0, MAX_MODEL_LABEL_CHARS - 1).join("")}…`;
}

function runModel(client: HostClient, threadId: string, runId: string): string | null {
  if (typeof client.getSnapshot !== "function") return null;
  const lines: ReadonlyArray<LogLine> = client.getSnapshot().state.threads?.[threadId]?.lines ?? [];
  let clientCache = confirmedRunModelCache.get(client);
  const cacheKey = `${threadId}\0${runId}`;
  const cached = clientCache?.get(cacheKey);
  if (cached !== undefined) return cached;

  // 1. Authoritative `run.accepted` actualExecution for this exact runId.
  for (let i = lines.length - 1; i >= 0; i -= 1) {
    const line = lines[i];
    if (!line || line.type !== "run.accepted" || line.runId !== runId) continue;
    const exec = line.actualExecution;
    if (exec) {
      const confirmedModel =
        exec.model && exec.model.status === "confirmed" && typeof exec.model.value === "string"
          ? exec.model.value
          : null;
      const chosen = confirmedModel ?? exec.requested?.model ?? null;
      const formatted = formatCursorModelLabel(chosen);
      if (formatted) {
        if (confirmedModel) {
          if (!clientCache) {
            clientCache = new Map();
            confirmedRunModelCache.set(client, clientCache);
          }
          if (clientCache.size > 512) clientCache.clear();
          clientCache.set(cacheKey, formatted);
        }
        return formatted;
      }
    }
  }

  // 2. Pre-`run.accepted` fallback: join `run.started.inputIds` to `input.accepted.modelOverride`.
  let runInputIds: ReadonlySet<string> | null = null;
  for (let i = lines.length - 1; i >= 0; i -= 1) {
    const line = lines[i];
    if (line && line.type === "run.started" && line.runId === runId && Array.isArray(line.inputIds)) {
      runInputIds = new Set(line.inputIds);
      break;
    }
  }
  if (runInputIds && runInputIds.size > 0) {
    for (let i = lines.length - 1; i >= 0; i -= 1) {
      const line = lines[i];
      if (line && line.type === "input.accepted" && runInputIds.has(line.inputId)) {
        const formatted = formatCursorModelLabel(line.modelOverride?.selection?.model);
        if (formatted) return formatted;
      }
    }
  }
  return null;
}

export function useAgentCursorModelLabel(
  client: HostClient | null,
  threadId: string,
  runId: string | null | undefined,
): string | null {
  const subscribeRun = (changed: () => void) => {
    if (!client || !threadId || !runId) return noopSubscribe();
    return client.subscribeThread?.(threadId, changed) ?? client.subscribe?.(changed) ?? noopSubscribe();
  };
  const model = useSyncExternalStore(
    subscribeRun,
    () => client && threadId && runId ? runModel(client, threadId, runId) : null,
    () => null,
  );
  return useSyncExternalStore(
    client && !model ? cardsSubscribeOf(client) : noopSubscribe,
    () => {
      if (model || !client || !threadId || typeof client.getSnapshot !== "function") return model;
      const card = findThreadCard(client.getSnapshot().state.cards ?? {}, threadId);
      return formatCursorModelLabel(card?.engine?.modelSelection?.model);
    },
    () => null,
  );
}
