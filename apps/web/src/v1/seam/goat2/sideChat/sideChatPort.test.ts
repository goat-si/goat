// sideChatPort.ts closing: a side chat this client archived stays out of the live list only until its card says archived,
// whichever of the archive reply and the archived card comes first.
import type { ThreadCard } from "@goat2/contracts-rs";
import { expect, it } from "vitest";
import { demoWorld } from "../../../../host/demoWorld.ts";
import type { CommandResult } from "../../../../host/wire.ts";
import { closeSideChats, liveSideChats } from "./sideChatPort";

const base = demoWorld().threads["t-copy"]!.card;
function card(id: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return { ...base, id, title: id, archivedAt: null, sideChatOf: null, parent: null, ...patch };
}

it("shows a side chat again when another client unarchives it, even if its archived card came before the archive reply", async () => {
  const cards: Record<string, ThreadCard> = {
    "t-main": card("t-main"),
    "t-side": card("t-side", { title: "Side 1", sideChatOf: "t-main" }),
  };
  let answer!: (result: CommandResult) => void;
  const client = {
    getSnapshot: () => ({ state: { cards, threads: {} }, outbox: [] }),
    command: () => new Promise<CommandResult>((resolve) => { answer = resolve; }),
  } as unknown as Parameters<typeof closeSideChats>[0];
  const live = () => liveSideChats(cards, "t-main").map((shell) => shell.id);
  expect(live()).toEqual(["t-side"]);

  closeSideChats(client, "t-main", ["t-side"]);
  // The archived card arrives, and the tab reconcile runs, before the archive reply.
  cards["t-side"] = card("t-side", { title: "Side 1", sideChatOf: "t-main", archivedAt: "2026-11-29T00:00:01.000Z" });
  expect(live()).toEqual([]);
  answer({ type: "command_result", reqId: "r1", ok: true, value: { threadId: "t-side" } } as unknown as CommandResult);
  await Promise.resolve();
  await Promise.resolve();

  cards["t-side"] = card("t-side", { title: "Side 1", sideChatOf: "t-main" });
  expect(live()).toEqual(["t-side"]);
});
