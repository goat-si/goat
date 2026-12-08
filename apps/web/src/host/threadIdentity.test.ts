// Audit P1-2 (AUDIT-SAME-PEN-UNIFIED-UX): a bare thread id opened from a thread on another machine resolves in the
// phone's order (apps/mobile/src/lib/mobileThreadLinks.ts resolveMobileThreadLink): the source machine, this machine,
// the one other machine holding it, else unheld so the caller asks the host (locate_thread).
import { describe, expect, it } from "vitest";
import { resolveThreadOpenKey, threadKey } from "./threadIdentity.ts";

type Card = { readonly id: string; readonly machine?: { readonly nodeId: string } | null };
const A = { nodeId: "peer-a" };
const B = { nodeId: "peer-b" };
const C = { nodeId: "peer-c" };
const cardsOf = (...cards: Card[]): Record<string, Card> => Object.fromEntries(cards.map((card) => [threadKey(card.id, card.machine), card]));

describe("resolveThreadOpenKey", () => {
  it("from a thread on A, a child only B holds opens on B", () => {
    expect(resolveThreadOpenKey(cardsOf({ id: "lane", machine: A }, { id: "child", machine: B }), "child", "peer-a"))
      .toEqual({ key: threadKey("child", B), held: true, ambiguous: false });
  });

  it("prefers the source machine, then this machine, then another machine", () => {
    const all = cardsOf({ id: "x", machine: A }, { id: "x" }, { id: "x", machine: B });
    expect(resolveThreadOpenKey(all, "x", "peer-a")).toEqual({ key: threadKey("x", A), held: true, ambiguous: false });
    expect(resolveThreadOpenKey(cardsOf({ id: "x" }, { id: "x", machine: B }), "x", "peer-a")).toEqual({ key: "x", held: true, ambiguous: false });
    expect(resolveThreadOpenKey(cardsOf({ id: "x" }, { id: "x", machine: B }), "x", null)).toEqual({ key: "x", held: true, ambiguous: false });
  });

  it("two other machines holding the id resolve to neither", () => {
    expect(resolveThreadOpenKey(cardsOf({ id: "x", machine: B }, { id: "x", machine: C }), "x", "peer-a"))
      .toEqual({ key: threadKey("x", A), held: false, ambiguous: true });
  });

  it("an id no card names stays unheld on the source machine, for the caller to look up", () => {
    expect(resolveThreadOpenKey(cardsOf({ id: "lane", machine: A }), "child", "peer-a")).toEqual({ key: threadKey("child", A), held: false, ambiguous: false });
    expect(resolveThreadOpenKey(cardsOf(), "child", null)).toEqual({ key: "child", held: false, ambiguous: false });
  });

  it("tries every written form at each step before the next step", () => {
    // The decoded id on the source machine wins over the written id on this machine.
    const cards = cardsOf({ id: "x%2Fy" }, { id: "x/y", machine: A });
    expect(resolveThreadOpenKey(cards, ["x%2Fy", "x/y"], "peer-a")).toEqual({ key: threadKey("x/y", A), held: true, ambiguous: false });
  });

  it("passes a machine-scoped key through", () => {
    const key = threadKey("x", C);
    expect(resolveThreadOpenKey(cardsOf({ id: "x", machine: B }), key, "peer-a")).toEqual({ key, held: false, ambiguous: false });
  });
});
