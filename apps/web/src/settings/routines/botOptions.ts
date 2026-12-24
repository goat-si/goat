// Apart from types.ts: the workspace calls this on its first frame, and types.ts brings the routine strings along.
import type { RoutineBotOption } from "./types.ts";

/** Active bots for the routine owner picker: the main bot first, then members by name. */
export function routineBotOptions(
  bots: Readonly<Record<string, { readonly botId: string; readonly name: string; readonly role: string; readonly sessionThreadId: string; readonly archivedAt?: string | undefined }>>,
): RoutineBotOption[] {
  return Object.values(bots)
    .filter((bot) => !bot.archivedAt && bot.sessionThreadId.trim().length > 0)
    .sort((a, b) => (a.role === "main") !== (b.role === "main") ? (a.role === "main" ? -1 : 1) : a.name.localeCompare(b.name))
    .map((bot) => ({ botId: bot.botId, name: bot.name, threadId: bot.sessionThreadId }));
}
