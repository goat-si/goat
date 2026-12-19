import type { AppEventAttemptView, AppEventCatalogItem } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import type { CommandBody } from "../../host/wire.ts";

export type AppEventResult<T> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly kind: "disconnected" | "unavailable" | "error"; readonly message?: string };

async function command<T>(client: HostClient | null, body: CommandBody, field: string, valid: (value: unknown) => value is T): Promise<AppEventResult<T>> {
  if (!client || client.getSnapshot().connection !== "open") return { ok: false, kind: "disconnected" };
  try {
    const result = await client.command(body);
    if (!result.ok) {
      const code = String(result.error?.code ?? "");
      const reason = result.error?.reason ?? "";
      const message = result.error?.message;
      const disconnected = [code, reason].some((part) => part === "not_connected" || part === "disconnected");
      const unsupported = [code, reason].some((part) => ["bad_frame", "unsupported", "unsupported_command", "not_available", "unimplemented"].includes(part)) || /not a valid [a-z0-9_]+ frame|unsupported command|unknown command|unknown variant/i.test(message ?? "");
      return { ok: false, kind: disconnected ? "disconnected" : unsupported ? "unavailable" : "error", ...(message ? { message } : {}) };
    }
    const payload: unknown = result.value;
    const value = payload && typeof payload === "object" ? (payload as Record<string, unknown>)[field] : undefined;
    return valid(value) ? { ok: true, value } : { ok: false, kind: "unavailable" };
  } catch {
    return { ok: false, kind: client.getSnapshot().connection === "open" ? "unavailable" : "disconnected" };
  }
}

/** Only instant (push) connections are offered: polled sources are not available yet. */
export async function listAppEventCatalog(client: HostClient | null): Promise<AppEventResult<AppEventCatalogItem[]>> {
  const result = await command<AppEventCatalogItem[]>(client, { type: "list_app_event_catalog" }, "appEventCatalog", Array.isArray);
  return result.ok ? { ok: true, value: result.value.filter((item) => item.transport === "push") } : result;
}

export function listAppEventAttempts(client: HostClient | null, scheduledTaskId: string): Promise<AppEventResult<AppEventAttemptView[]>> {
  return command(client, { type: "list_app_event_attempts", scheduledTaskId }, "appEventAttempts", Array.isArray);
}

export function testAppEventTask(client: HostClient | null, scheduledTaskId: string, text?: string): Promise<AppEventResult<AppEventAttemptView>> {
  return command(client, { type: "test_app_event_task", scheduledTaskId, ...(text !== undefined ? { text } : {}) }, "appEventAttempt", (value): value is AppEventAttemptView => value !== null && typeof value === "object" && !Array.isArray(value));
}
