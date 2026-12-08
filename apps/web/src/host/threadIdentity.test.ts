// Audit P1-2 (AUDIT-SAME-PEN-UNIFIED-UX): a bare goat-thread link inside a thread on another machine resolves as GOAT 1
// (packages/v1/shared/src/threadLinks.ts:171-192) and the phone (apps/mobile/src/lib/mobileThreadLinks.ts) do: the
// source machine, then the one other machine holding the id, else unheld so the caller asks the host (locate_thread).
// A child row or a turn's card of a thread on another machine knows the thread runs there and stays there.
import { describe, expect, it } from "vitest";
import { resolveThreadLinkKey, resolveThreadOpenKey, threadKey } from "./threadIdentity.ts";

type Card = { readonly id: string; readonly machine?: { readonly nodeId: string; readonly name: string } | null };
const A = { nodeId: "peer-a", name: "Machine A" };
const B = { nodeId: "peer-b", name: "Machine B" };
const C = { nodeId: "peer-c", name: "Machine C" };
const cardsOf = (...cards: Card[]): Record<string, Card> => Object.fromEntries(cards.map((card) => [threadKey(card.id, card.machine), card]));

describe("resolveThreadLinkKey", () => {
  it("from a thread on A, a child only B holds opens on B", () => {
    expect(resolveThreadLinkKey(cardsOf({ id: "lane", machine: A }, { id: "child", machine: B }), ["child"], "peer-a"))
      .toEqual({ key: threadKey("child", B), held: true, ambiguous: false });
  });

  it("the source machine wins; else the one other machine holding the id, this machine included", () => {
    expect(resolveThreadLinkKey(cardsOf({ id: "x", machine: A }, { id: "x" }, { id: "x", machine: B }), ["x"], "peer-a"))
      .toEqual({ key: threadKey("x", A), held: true, ambiguous: false });
    expect(resolveThreadLinkKey(cardsOf({ id: "x" }), ["x"], "peer-a")).toEqual({ key: "x", held: true, ambiguous: false });
    expect(resolveThreadLinkKey(cardsOf({ id: "x" }, { id: "x", machine: B }), ["x"], null)).toEqual({ key: "x", held: true, ambiguous: false });
  });

  it("two machines other than the source holding the id resolve to neither, this machine included", () => {
    expect(resolveThreadLinkKey(cardsOf({ id: "x", machine: B }, { id: "x", machine: C }), ["x"], "peer-a"))
      .toEqual({ key: threadKey("x", A), held: false, ambiguous: true });
    expect(resolveThreadLinkKey(cardsOf({ id: "x" }, { id: "x", machine: B }), ["x"], "peer-a"))
      .toEqual({ key: threadKey("x", A), held: false, ambiguous: true });
  });

  it("an id no card names stays unheld on the source machine, for the caller to look up", () => {
    expect(resolveThreadLinkKey(cardsOf({ id: "lane", machine: A }), ["child"], "peer-a")).toEqual({ key: threadKey("child", A), held: false, ambiguous: false });
    expect(resolveThreadLinkKey(cardsOf(), ["child"], null)).toEqual({ key: "child", held: false, ambiguous: false });
  });

  it("tries every written form at each step before the next step", () => {
    // The decoded id on the source machine wins over the written id on another machine.
    const cards = cardsOf({ id: "x%2Fy" }, { id: "x/y", machine: A });
    expect(resolveThreadLinkKey(cards, ["x%2Fy", "x/y"], "peer-a")).toEqual({ key: threadKey("x/y", A), held: true, ambiguous: false });
  });

  it("passes a machine-scoped key through", () => {
    const key = threadKey("x", C);
    expect(resolveThreadLinkKey(cardsOf({ id: "x", machine: B }), [key], "peer-a")).toEqual({ key, held: false, ambiguous: false });
  });
});

describe("a child of a thread on another machine stays on that machine before its card arrives", () => {
  it("resolveThreadOpenKey (child rows, turn cards) keeps the source machine over a same-id card elsewhere", () => {
    expect(resolveThreadOpenKey(cardsOf({ id: "child" }, { id: "lane", machine: A }), "child", "peer-a")).toEqual({ key: threadKey("child", A), held: false, ambiguous: false });
    expect(resolveThreadOpenKey(cardsOf({ id: "child", machine: B }), "child", "peer-a")).toEqual({ key: threadKey("child", A), held: false, ambiguous: false });
  });
});
