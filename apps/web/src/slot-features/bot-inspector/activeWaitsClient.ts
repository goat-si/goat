import type { BotPendingWakeItem, BotWaitItem, BotWaitsSnapshot } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import type { CommandBody, CommandError, CommandResult, CommandValue } from "../../host/wire.ts";

/**
 * Host commands the active-waits panel needs. HostClient satisfies this, and tests can pass a fake.
 */
export interface BotWaitsHostPort {
  getSnapshot(): { readonly connection: string };
  command(body: CommandBody): Promise<CommandResult>;
}

export type BotWaitsListResult =
  | { readonly ok: true; readonly waits: readonly BotWaitItem[]; readonly pendingWakes: readonly BotPendingWakeItem[] }
  | { readonly ok: false; readonly kind: "disconnected" | "unavailable" | "error"; readonly message?: string };

export type BotWaitsCancelResult =
  | { readonly ok: true; readonly waitId: string; readonly cancelled: true }
  | { readonly ok: false; readonly kind: "disconnected" | "unavailable" | "not_found" | "error"; readonly message?: string };

export interface BotWaitsStorePort {
  listWaits(botId?: string): Promise<BotWaitsListResult>;
  cancelWait(waitId: string): Promise<BotWaitsCancelResult>;
}

const CONTROL_CHARS = /[\u0000-\u001F\u007F\u200B-\u200D\uFEFF]/g;

/** Visible text with control characters and extra whitespace removed. */
export function cleanWaitText(value: string): string {
  return value.replace(CONTROL_CHARS, "").replace(/\s+/g, " ").trim();
}

function stripLooseUrl(raw: string): string {
  const noHash = raw.split("#")[0] ?? "";
  const noQuery = noHash.split("?")[0] ?? "";
  return noQuery.replace(/^([a-z][a-z0-9+.-]*:\/\/)[^/@]*@/i, "$1");
}

function stripUrlSecrets(raw: string): string {
  try {
    const url = new URL(raw);
    if (url.protocol !== "http:" && url.protocol !== "https:") return stripLooseUrl(raw);
    url.search = "";
    url.hash = "";
    url.username = "";
    url.password = "";
    return url.toString();
  } catch {
    return stripLooseUrl(raw);
  }
}

/**
 * Target shown in the inspector. URL watches drop userinfo, query and fragment the way the host does.
 * Other kinds keep the cleaned path, pid or thread id.
 */
export function sanitizeWaitTarget(kind: string, raw: string): string {
  const cleaned = cleanWaitText(raw);
  if (kind !== "url_contains" && kind !== "url_missing") return cleaned;
  return stripUrlSecrets(cleaned);
}

export const WAIT_TARGET_DISPLAY_LIMIT = 72;

/** Shortens a long target from the middle so the start and the end both stay visible. */
export function truncateWaitTarget(value: string, limit = WAIT_TARGET_DISPLAY_LIMIT): string {
  if (value.length <= limit) return value;
  if (limit <= 1) return value.slice(0, Math.max(0, limit));
  const room = limit - 1;
  const head = Math.ceil(room / 2);
  const tail = Math.floor(room / 2);
  return value.slice(0, head) + "…" + value.slice(value.length - tail);
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function asId(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value : null;
}

function optionalText(value: unknown): string | undefined {
  if (typeof value !== "string") return undefined;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : undefined;
}

function failureMessage(error: CommandError | undefined): { readonly message: string } | Record<string, never> {
  const message = error?.message?.trim();
  return message ? { message } : {};
}

function isUnsupportedCommand(result: CommandResult): boolean {
  const code = String(result.error?.code ?? "");
  const reason = result.error?.reason ?? "";
  const message = result.error?.message ?? "";
  return (
    code === "bad_frame" ||
    code === "unsupported" ||
    code === "unsupported_command" ||
    code === "not_available" ||
    code === "unimplemented" ||
    reason === "unsupported" ||
    reason === "unsupported_command" ||
    reason === "not_available" ||
    reason === "unimplemented" ||
    reason === "bad_frame" ||
    /not a valid [a-z0-9_]+ frame/i.test(message) ||
    /unsupported command/i.test(message) ||
    /unknown command/i.test(message) ||
    /unknown variant/i.test(message)
  );
}

function isDisconnectedResult(result: CommandResult): boolean {
  const code = String(result.error?.code ?? "");
  const reason = result.error?.reason ?? "";
  return code === "not_connected" || code === "disconnected" || reason === "not_connected" || reason === "disconnected";
}

function parseWait(raw: unknown): BotWaitItem | null {
  if (!isRecord(raw) || typeof raw.target !== "string") return null;
  const waitId = asId(raw.waitId);
  const botId = asId(raw.botId);
  const threadId = asId(raw.threadId);
  const kind = asId(raw.kind);
  const state = asId(raw.state);
  const createdAt = asId(raw.createdAt);
  const expiresAt = asId(raw.expiresAt);
  const nextPollAt = asId(raw.nextPollAt);
  if (!waitId || !botId || !threadId || !kind || !state || !createdAt || !expiresAt || !nextPollAt) return null;
  const workerThreadId = asId(raw.workerThreadId) ?? undefined;
  const label = optionalText(raw.label);
  const lastError = optionalText(raw.lastError);
  const firedReason = optionalText(raw.firedReason);
  const firedAt = asId(raw.firedAt) ?? undefined;
  const sawText = typeof raw.sawText === "boolean" ? raw.sawText : undefined;
  return {
    waitId,
    botId,
    threadId,
    kind,
    target: raw.target,
    state,
    createdAt,
    expiresAt,
    nextPollAt,
    ...(workerThreadId ? { workerThreadId } : {}),
    ...(label ? { label } : {}),
    ...(lastError ? { lastError } : {}),
    ...(firedReason ? { firedReason } : {}),
    ...(firedAt ? { firedAt } : {}),
    ...(sawText !== undefined ? { sawText } : {}),
  };
}

function parseWake(raw: unknown): BotPendingWakeItem | null {
  if (!isRecord(raw) || typeof raw.target !== "string") return null;
  const waitId = asId(raw.waitId);
  const botId = asId(raw.botId);
  const threadId = asId(raw.threadId);
  const kind = asId(raw.kind);
  const reason = optionalText(raw.reason);
  if (!waitId || !botId || !threadId || !kind || !reason) return null;
  if (typeof raw.attempts !== "number" || !Number.isFinite(raw.attempts) || raw.attempts < 0) return null;
  const label = optionalText(raw.label);
  const firedAt = asId(raw.firedAt) ?? undefined;
  return {
    waitId,
    botId,
    threadId,
    kind,
    reason,
    target: raw.target,
    attempts: Math.round(raw.attempts),
    ...(label ? { label } : {}),
    ...(firedAt ? { firedAt } : {}),
  };
}

function readSnapshot(
  value: CommandValue | undefined,
): { readonly waits: readonly BotWaitItem[]; readonly pendingWakes: readonly BotPendingWakeItem[] } | null {
  const snapshot: BotWaitsSnapshot | undefined = value?.botWaits;
  if (!snapshot || !Array.isArray(snapshot.waits) || !Array.isArray(snapshot.pendingWakes)) return null;
  const waits: BotWaitItem[] = [];
  for (const item of snapshot.waits) {
    const parsed = parseWait(item);
    if (parsed) waits.push(parsed);
  }
  const pendingWakes: BotPendingWakeItem[] = [];
  for (const item of snapshot.pendingWakes) {
    const parsed = parseWake(item);
    if (parsed) pendingWakes.push(parsed);
  }
  return { waits, pendingWakes };
}

function classifyFailure(result: CommandResult): BotWaitsListResult {
  if (isDisconnectedResult(result)) return { ok: false, kind: "disconnected" };
  if (isUnsupportedCommand(result)) return { ok: false, kind: "unavailable", ...failureMessage(result.error) };
  return { ok: false, kind: "error", ...failureMessage(result.error) };
}

/**
 * Host-backed BotWaitsStorePort. Sends list_bot_waits and cancel_bot_wait, and maps a closed
 * socket, an unsupported frame and any other command error the same way the routines adapter does.
 */
export function createHostBotWaitsStore(client: BotWaitsHostPort | HostClient | null): BotWaitsStorePort {
  return {
    async listWaits(botId?: string): Promise<BotWaitsListResult> {
      if (!client || client.getSnapshot().connection !== "open") return { ok: false, kind: "disconnected" };
      const scope = botId?.trim();
      const result = await client.command({ type: "list_bot_waits", ...(scope ? { botId: scope } : {}) });
      if (!result.ok) return classifyFailure(result);
      const snapshot = readSnapshot(result.value);
      if (!snapshot) return { ok: false, kind: "unavailable" };
      return { ok: true, waits: snapshot.waits, pendingWakes: snapshot.pendingWakes };
    },

    async cancelWait(waitId: string): Promise<BotWaitsCancelResult> {
      const id = waitId.trim();
      if (!id) return { ok: false, kind: "error" };
      if (!client || client.getSnapshot().connection !== "open") return { ok: false, kind: "disconnected" };
      const result = await client.command({ type: "cancel_bot_wait", waitId: id });
      if (!result.ok) {
        if (isDisconnectedResult(result)) return { ok: false, kind: "disconnected" };
        if (isUnsupportedCommand(result)) return { ok: false, kind: "unavailable", ...failureMessage(result.error) };
        if (result.error?.code === "not_found" || result.error?.reason === "not_found") {
          return { ok: false, kind: "not_found", ...failureMessage(result.error) };
        }
        return { ok: false, kind: "error", ...failureMessage(result.error) };
      }
      const cancelled = result.value?.botWaitCancelled;
      if (!cancelled || cancelled.cancelled !== true || cancelled.waitId.trim().length === 0) {
        return { ok: false, kind: "error" };
      }
      return { ok: true, waitId: cancelled.waitId, cancelled: true };
    },
  };
}

export type BotWaitsResourceSnapshot =
  | { readonly kind: "loading" }
  | {
      readonly kind: "ready";
      readonly waits: readonly BotWaitItem[];
      readonly pendingWakes: readonly BotPendingWakeItem[];
    }
  | { readonly kind: "unavailable" }
  | { readonly kind: "error"; readonly message: string | null };

export interface BotWaitsResource {
  subscribe(listener: () => void): () => void;
  getSnapshot(): BotWaitsResourceSnapshot;
  reload(): void;
  beginCancel(): void;
  removeWait(waitId: string): void;
}

/** Subscribable external resource for `ActiveWaitsPanel` (`useSyncExternalStore`, zero React effect hooks). */
export function createBotWaitsResource(
  store: BotWaitsStorePort,
  botId: string | null,
  open: boolean,
  startInterval: (callback: () => void) => () => void,
  initialSnapshot?: BotWaitsResourceSnapshot,
): BotWaitsResource {
  const scope = botId?.trim() ? botId.trim() : undefined;
  let active = false;
  let generation = 0;
  let stopInterval: (() => void) | null = null;
  let snapshot: BotWaitsResourceSnapshot =
    initialSnapshot ??
    (scope === undefined && open ? { kind: "ready", waits: [], pendingWakes: [] } : { kind: "loading" });
  const listeners = new Set<() => void>();

  const emit = (next: BotWaitsResourceSnapshot) => {
    snapshot = next;
    for (const listener of listeners) listener();
  };

  const ask = (quiet: boolean) => {
    if (!open || !active) return;
    if (scope === undefined) {
      if (snapshot.kind !== "ready" || snapshot.waits.length > 0 || snapshot.pendingWakes.length > 0) {
        emit({ kind: "ready", waits: [], pendingWakes: [] });
      }
      return;
    }
    const token = ++generation;
    if (!quiet && snapshot.kind !== "ready" && snapshot.kind !== "loading") emit({ kind: "loading" });
    void store
      .listWaits(scope)
      .then((result) => {
        if (!active || token !== generation) return;
        if (result.ok) {
          emit({ kind: "ready", waits: result.waits, pendingWakes: result.pendingWakes });
          return;
        }
        if (result.kind === "unavailable") {
          emit({ kind: "unavailable" });
          return;
        }
        if (quiet) return;
        if (result.kind === "disconnected") {
          if (snapshot.kind !== "ready" && snapshot.kind !== "loading") emit({ kind: "loading" });
          return;
        }
        emit({ kind: "error", message: result.message ?? null });
      })
      .catch((error: unknown) => {
        if (!active || token !== generation || quiet) return;
        emit({ kind: "error", message: error instanceof Error ? error.message : null });
      });
  };

  const syncPolling = () => {
    stopInterval?.();
    stopInterval = null;
    if (!active || !open) return;
    ask(false);
    if (scope !== undefined) {
      stopInterval = startInterval(() => ask(true));
    }
  };

  return {
    subscribe(listener) {
      listeners.add(listener);
      if (!active) {
        active = true;
        syncPolling();
      }
      return () => {
        listeners.delete(listener);
        if (listeners.size === 0) {
          active = false;
          generation += 1;
          stopInterval?.();
          stopInterval = null;
        }
      };
    },
    getSnapshot() {
      return snapshot;
    },
    reload() {
      if (active && open) ask(false);
    },
    beginCancel() {
      generation += 1;
    },
    removeWait(waitId) {
      generation += 1;
      if (snapshot.kind !== "ready") return;
      emit({
        kind: "ready",
        waits: snapshot.waits.filter((wait) => wait.waitId !== waitId),
        pendingWakes: snapshot.pendingWakes,
      });
    },
  };
}
