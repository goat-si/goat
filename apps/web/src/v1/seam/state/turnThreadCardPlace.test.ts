// Review round 1 P1 of audit P1-2: a hostless task.create or thread.send from a thread on machine A starts or messages
// the thread on A; before A relays its card, the turn's card links A, never a same-id card on this or another machine.
import { describe, expect, it } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { threadKey } from "../../../host/threadIdentity.ts";
import { lookupTurnThreadCard } from "./turnThreadCardPlace.ts";

const A = { nodeId: "peer-a", name: "Machine A" };
const B = { nodeId: "peer-b", name: "Machine B" };
const card = (id: string, machine?: { nodeId: string; name: string }) => ({ id, ...(machine ? { machine } : {}) }) as unknown as ThreadCard;

describe("lookupTurnThreadCard for a hostless place in a thread on another machine", () => {
  it("links machine A while its card has not arrived, even when this machine or B holds a card with that id", () => {
    const cards: Record<string, ThreadCard> = {
      [threadKey("lane", A)]: card("lane", A),
      child: card("child"),
      [threadKey("child", B)]: card("child", B),
    };
    expect(lookupTurnThreadCard(cards, { threadId: "child", host: null, nodeId: null }, "peer-a")).toEqual({ key: null, machine: A, ambiguous: false });
  });
});
