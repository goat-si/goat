// A window that cannot hear the app's other windows cannot know a person took a tab there: it keeps no evidence that the
// agent drives a tab, so every browser card stays masked (personHold.ts; coordinator 2026-12-05, review R2 of f99e90029e7).
import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import { afterEach, expect, it, vi } from "vitest";

const thread = "t-hold";
const tab = JSON.stringify(["goat2-local", thread, null, "tab-1"]);
const frame = (sequence: number, phase: "moving" | "acting"): AgentCursorSnapshot => ({
  identity: { environmentId: "goat2-local", runId: "r", turnId: "u", targetId: tab, generation: 1, sequence },
  phase,
  point: { fx: 0.5, fy: 0.5 },
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.resetModules();
});

async function freshWindow() {
  vi.resetModules();
  return import("./personHold.ts");
}

it("shows a tab once the agent acts on it when the channel to the other windows works", async () => {
  const hold = await freshWindow();
  hold.noteAgentCursorFrame(thread, frame(1, "moving"));
  hold.noteAgentCursorFrame(thread, frame(2, "acting"));
  expect(hold.usePersonHeldBrowserTabs.getState().agentTabs.has(tab)).toBe(true);
});

it("keeps every card masked when the channel cannot be created", async () => {
  vi.stubGlobal("BroadcastChannel", class {
    constructor() {
      throw new DOMException("Blocked", "SecurityError");
    }
  });
  const hold = await freshWindow();
  expect(() => {
    hold.noteAgentCursorFrame(thread, frame(1, "moving"));
    hold.noteAgentCursorFrame(thread, frame(2, "acting"));
  }).not.toThrow();
  const state = hold.usePersonHeldBrowserTabs.getState();
  expect(state.agentTabs.has(tab)).toBe(false);
  expect(state.agentThreads.has(thread)).toBe(false);
});

it("keeps every card masked when the channel has no BroadcastChannel at all", async () => {
  vi.stubGlobal("BroadcastChannel", undefined);
  const hold = await freshWindow();
  hold.noteAgentCursorFrame(thread, frame(1, "moving"));
  hold.noteAgentCursorFrame(thread, frame(2, "acting"));
  expect(hold.usePersonHeldBrowserTabs.getState().agentTabs.has(tab)).toBe(false);
});

it("survives a failed send and drops this window's evidence from then on", async () => {
  vi.stubGlobal("BroadcastChannel", class {
    onmessage: unknown = null;
    postMessage() {
      throw new DOMException("Could not send", "DataCloneError");
    }
    close() {}
  });
  const hold = await freshWindow();
  hold.noteAgentCursorFrame(thread, frame(1, "moving"));
  hold.noteAgentCursorFrame(thread, frame(2, "acting"));
  expect(hold.usePersonHeldBrowserTabs.getState().agentTabs.has(tab)).toBe(true);
  const other = JSON.stringify(["goat2-local", thread, null, "tab-2"]);
  expect(() => hold.notePersonInput(thread, other, "human", null)).not.toThrow();
  expect(hold.usePersonHeldBrowserTabs.getState().holds[other]).toBe(thread);
  // The other windows did not hear it: this window can no longer vouch for any tab either, and never will again.
  expect(hold.usePersonHeldBrowserTabs.getState().agentTabs.size).toBe(0);
  hold.noteAgentCursorFrame(thread, frame(3, "moving"));
  hold.noteAgentCursorFrame(thread, frame(4, "acting"));
  expect(hold.usePersonHeldBrowserTabs.getState().agentTabs.has(tab)).toBe(false);
});
