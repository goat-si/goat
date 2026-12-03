import { describe, expect, it } from "vitest";
import type { ThreadView } from "../host/store.ts";
import type { ThreadCard } from "../host/wire.ts";
import { hasCompactableConversation, trimComposerMessage } from "./compactAvailability.ts";

const card = {} as ThreadCard;
const view = (lines: unknown[], hasOlder = false) => ({ lines, hasOlder }) as ThreadView;
const message = (text: string, attachments: unknown[] = []) => ({ type: "item.completed", item: { type: "user_message", text, attachments } });

describe("compactable conversation", () => {
  it("requires a real user message or older known history", () => {
    expect(hasCompactableConversation(view([]), card)).toBe(false);
    expect(hasCompactableConversation(view([message("/compact")]), card)).toBe(false);
    expect(hasCompactableConversation(view([message("  /compact")]), card)).toBe(true);
    expect(hasCompactableConversation(view([message("hello")]), card)).toBe(true);
    expect(hasCompactableConversation(view([message("/compact", [{}])]), card)).toBe(true);
    expect(hasCompactableConversation(view([], true), { ...card, latestUserMessageAt: "2026-01-01T00:00:00Z" })).toBe(true);
  });
  it("preserves leading whitespace on literal compact text", () => {
    expect(trimComposerMessage("  /compact ")).toBe("  /compact");
    expect(trimComposerMessage("  /compact notes ")).toBe("  /compact notes");
    expect(trimComposerMessage("/compact ")).toBe("/compact");
    expect(trimComposerMessage("  hello  ")).toBe("hello");
  });
});
