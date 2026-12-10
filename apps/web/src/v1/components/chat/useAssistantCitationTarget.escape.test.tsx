// @vitest-environment jsdom
// Escape stack tier 4 (ui-state/escapeStack.ts): the Escape that dismisses a citation highlight is consumed, so the
// daily shortcuts' stop_turn (window bubble, skips a prevented event) never also stops the running turn.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AssistantCitationRequest } from "./AssistantCitationSource";
import { useAssistantCitationTarget } from "./useAssistantCitationTarget";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let unmount: (() => void) | null = null;
afterEach(() => {
  unmount?.();
  unmount = null;
  document.body.innerHTML = "";
});

function Probe({ request }: { request: AssistantCitationRequest }) {
  useAssistantCitationTarget({ request, phase: null, viewport: null, onManualNavigation: vi.fn() });
  return null;
}

describe("useAssistantCitationTarget Escape", () => {
  it("consumes the Escape that dismisses the citation, and only that one", () => {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    const request = { key: "c1", citation: {} } as unknown as AssistantCitationRequest;
    act(() => root.render(createElement(Probe, { request })));
    unmount = () => act(() => root.unmount());
    const first = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
    act(() => { document.body.dispatchEvent(first); });
    expect(first.defaultPrevented).toBe(true);
    const second = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
    act(() => { document.body.dispatchEvent(second); });
    expect(second.defaultPrevented).toBe(false);
  });
});

