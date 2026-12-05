import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import type { ThreadView } from "../host/store.ts";
import type { ThreadCard } from "../host/wire.ts";
import { hasCompactableConversation, isPlainCompactCommand, trimComposerMessage } from "./compactAvailability.ts";

const card = {} as ThreadCard;
const view = (lines: unknown[], hasOlder = false) => ({ lines, hasOlder }) as ThreadView;

describe("compactable conversation", () => {
  it("does not count an accepted or cancelled queued input, even when older pages are missing", () => {
    const input = JSON.parse(readFileSync(new URL("./fixtures/compact-real-host-input.json", import.meta.url), "utf8"));
    const changed = (change: object) => ({ type: "input.changed", inputId: input.inputId, ...change });
    const timestampedCard = { ...card, latestUserMessageAt: input.at };
    expect(hasCompactableConversation(view([input]), { ...timestampedCard, hasDeliveredConversation: false })).toBe(false);
    expect(hasCompactableConversation(view([input, changed({ cancelled: true })], true), timestampedCard)).toBe(false);
    expect(hasCompactableConversation(view([], true), { ...timestampedCard, hasDeliveredConversation: false })).toBe(false);
    expect(hasCompactableConversation(view([{ ...changed({ cancelled: true }), at: "2026-12-04T00:00:00Z" }], true), timestampedCard)).toBe(false);
    expect(hasCompactableConversation(view([changed({ cancelled: true })], true), { ...card, hasDeliveredConversation: true })).toBe(true);
    expect(hasCompactableConversation(view([], true), { ...card, hasDeliveredConversation: true })).toBe(true);
    expect(hasCompactableConversation(view([], true), timestampedCard)).toBe(false);
  });
  it("treats a compact payload with attachments or context as ordinary text", () => {
    expect(isPlainCompactCommand("/compact", [], [])).toBe(true);
    expect(isPlainCompactCommand("/compact", [{}], [])).toBe(false);
    expect(isPlainCompactCommand("/compact", [], [{}])).toBe(false);
  });
  it("preserves leading whitespace on literal compact text", () => {
    expect(trimComposerMessage("  /compact ")).toBe("  /compact");
    expect(trimComposerMessage("  /compact notes ")).toBe("  /compact notes");
    expect(trimComposerMessage("/compact ")).toBe("/compact");
    expect(trimComposerMessage("  hello  ")).toBe("hello");
  });
});

describe("review r1 P2s", () => {
  it("classifies compact like the host for each driver", () => {
    expect(isPlainCompactCommand(" /compact", [], [], "pi")).toBe(true);
    expect(isPlainCompactCommand("  /compact keep notes", [], [], "omo")).toBe(true);
    expect(isPlainCompactCommand("/COMPACT", [], [], "pi")).toBe(false);
    expect(isPlainCompactCommand(" /compact", [], [], "codex")).toBe(false);
    expect(isPlainCompactCommand("/COMPACT", [], [], "codex")).toBe(true);
    expect(isPlainCompactCommand(" /compact", [{}], [], "pi")).toBe(false);
  });
  it("without a projection, an echoed user message still proves delivery", () => {
    const item = (text: string) => ({ type: "item.completed", item: { id: "u", type: "user_message", text, attachments: [] } });
    expect(hasCompactableConversation(view([item("hello")]), card)).toBe(true);
    expect(hasCompactableConversation(view([item("/compact")]), card)).toBe(false);
    expect(hasCompactableConversation(view([item("hello")]), { ...card, hasDeliveredConversation: false })).toBe(false);
  });
});
