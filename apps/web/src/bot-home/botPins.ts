// Bot pins on the host: a bot is pinned when its session thread is (pin_thread, reorder_pinned_thread, unpin_thread), so
// every device shows the same shelf. Pins made before this, kept in one window's storage, move to the host once.
import { useEffect } from "react";
import { pinOrderKeyBetween, planPinnedReorder } from "@goat2/client/thread-sort";
import type { BotRowData } from "../host/cardSelectors.ts";
import type { HostClient } from "../host/client.ts";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import type { UiState } from "../ui-state/uiState.ts";
import { pinnedBotIds } from "./botHomeModel.ts";

const machineOf = (row: BotRowData) => (row.card?.machine ? { machine: row.card.machine } : {});

/** Pins the bot at `index` among the pinned ones (the end without one), or moves it there. False: the host refused. */
export async function pinBot(client: HostClient, rows: readonly BotRowData[], botId: string, index?: number): Promise<boolean> {
  const row = rows.find((candidate) => candidate.botId === botId);
  if (!row?.threadId || !row.card || row.role === "main") return false;
  const others = pinnedBotIds(rows).filter((id) => id !== botId);
  const at = index === undefined ? others.length : Math.max(0, Math.min(index, others.length));
  const keysById = new Map(rows.map((candidate) => [candidate.botId, candidate.card?.pinnedAt ? candidate.card.pinOrderKey : null]));
  const plan = planPinnedReorder({ orderedIds: [...others.slice(0, at), botId, ...others.slice(at)], keysById, movedId: botId });
  const own = plan.find((step) => step.id === botId)?.orderKey;
  if (!row.card.pinnedAt) {
    const pinned = await client.command({ type: "pin_thread", threadId: row.threadId, ...(own ? { orderKey: own } : {}), ...machineOf(row) });
    if (!pinned.ok) return false;
  }
  // Neighbours without a key get one too, so the order the person sees is the order every device sorts by.
  for (const step of plan) {
    if (step.id === botId && !row.card.pinnedAt) continue;
    const target = rows.find((candidate) => candidate.botId === step.id);
    if (!target?.threadId) continue;
    const moved = await client.command({ type: "reorder_pinned_thread", threadId: target.threadId, orderKey: step.orderKey, ...machineOf(target) });
    if (!moved.ok) return false;
  }
  return true;
}

export async function unpinBot(client: HostClient, rows: readonly BotRowData[], botId: string): Promise<boolean> {
  const row = rows.find((candidate) => candidate.botId === botId);
  if (!row?.threadId) return false;
  return (await client.command({ type: "unpin_thread", threadId: row.threadId, ...machineOf(row) })).ok;
}

/** Moves this window's old pins to the host in their order. Those the host refused stay for the next try. */
export async function movePinsToHost(client: HostClient, rows: readonly BotRowData[], pinned: readonly string[]): Promise<string[]> {
  const kept: string[] = [];
  let last = pinnedBotIds(rows).flatMap((id) => rows.find((row) => row.botId === id)?.card?.pinOrderKey ?? []).at(-1) ?? null;
  for (const botId of pinned) {
    const row = rows.find((candidate) => candidate.botId === botId);
    // A bot this home does not list now (another computer's, perhaps) keeps its pin here until it does.
    if (!row) { kept.push(botId); continue; }
    // The main bot always leads, and one already pinned needs nothing.
    if (row.role === "main" || row.card?.pinnedAt) continue;
    if (!row.threadId || !row.card) { kept.push(botId); continue; }
    const orderKey = pinOrderKeyBetween(last, null);
    const result = await client.command({ type: "pin_thread", threadId: row.threadId, ...(orderKey ? { orderKey } : {}), ...machineOf(row) });
    if (result.ok) last = orderKey ?? last;
    else kept.push(botId);
  }
  return kept;
}

const moving = new WeakSet<HostClient>();

export function useMovePinsToHost(ui: Pick<UiState, "pinned">, setUi: (patch: Partial<UiState>) => void, rows: readonly BotRowData[]): void {
  const client = useClient();
  const ready = useHostSelector((s) => s.connection === "open" && s.state.cardsCaughtUp && !s.demo, Object.is);
  const { pinned } = ui;
  // ratchet-allow react-effect-hooks -- Moves pins from this window's storage to the host once its bots have arrived.
  useEffect(() => {
    // One try per window start: a refusal is not asked again on every card change.
    if (!ready || pinned.length === 0 || rows.length === 0 || moving.has(client)) return;
    moving.add(client);
    void movePinsToHost(client, rows, pinned).then((kept) => setUi({ pinned: kept }), () => undefined);
  }, [client, ready, pinned, rows, setUi]);
}
