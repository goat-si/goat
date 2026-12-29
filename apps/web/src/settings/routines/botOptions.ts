// Apart from types.ts: the workspace calls this on its first frame, and types.ts brings the routine strings along.
import type { RoutineBotOption } from "./types.ts";

/** The chat a new routine opens bound to: the bot's on `machineId` (null: this computer). Every computer's main bot has
 * the same id, so the id alone could pick another computer's. */
export function routineDraftThread(
  rows: readonly { readonly botId: string; readonly threadId: string | null; readonly card: { readonly machine?: { readonly nodeId: string } | null | undefined } | null }[],
  botId: string | null | undefined,
  machineId: string | null | undefined,
): string | null {
  if (!botId) return null;
  return rows.find((row) => row.botId === botId && (row.card?.machine?.nodeId ?? null) === (machineId ?? null))?.threadId ?? null;
}

/** The workspace's side of the Routines page: the chosen computer and the bot a new routine is drafted for. Another
 * computer drops the draft, which belongs to a bot of the one before. */
export function routinesModeChoice(
  rows: Parameters<typeof routineDraftThread>[0],
  ui: { readonly routineDraftBotId?: string | null; readonly routinesMachineId?: string | null },
  setUi: (patch: { routineDraftBotId: null; routinesMachineId?: string | null }) => void,
) {
  const draft = routineDraftThread(rows, ui.routineDraftBotId, ui.routinesMachineId);
  return {
    selectedMachineId: ui.routinesMachineId ?? null,
    onSelectMachine: (nodeId: string | null) => setUi({ routinesMachineId: nodeId, routineDraftBotId: null }),
    ...(draft ? { draftBotThreadId: draft, onDraftDone: () => setUi({ routineDraftBotId: null }) } : {}),
  };
}

/** Active bots for the routine owner picker: the main bot first, then members by name. */
export function routineBotOptions(
  bots: Readonly<Record<string, { readonly botId: string; readonly name: string; readonly role: string; readonly sessionThreadId: string; readonly archivedAt?: string | undefined }>>,
): RoutineBotOption[] {
  return Object.values(bots)
    .filter((bot) => !bot.archivedAt && bot.sessionThreadId.trim().length > 0)
    .sort((a, b) => (a.role === "main") !== (b.role === "main") ? (a.role === "main" ? -1 : 1) : a.name.localeCompare(b.name))
    .map((bot) => ({ botId: bot.botId, name: bot.name, threadId: bot.sessionThreadId }));
}
