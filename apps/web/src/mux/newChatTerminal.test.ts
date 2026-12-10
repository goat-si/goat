// The sidebar's [>_] New terminal keycap beside + New chat (MUX-2/MUX-4): it opens a terminal in the open chat's folder,
// and on the New chat screen it starts that chat and opens a terminal beside it, so it is never a dead button there.
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  newChatTerminalReady,
  registerNewChatStarter,
  registerNewChatTerminalRunner,
  resolveQuickTerminal,
  subscribeNewChatTerminalRunner,
} from "./newChatTerminal.ts";

const releases: Array<() => void> = [];
afterEach(() => {
  for (const release of releases.splice(0)) release();
});

describe("resolveQuickTerminal", () => {
  it("opens in the open chat's folder when there is one", () => {
    expect(resolveQuickTerminal({ threadReady: true, newChatReady: true })).toBe("thread");
  });

  it("starts the New chat with a terminal beside it when no chat is open", () => {
    expect(resolveQuickTerminal({ threadReady: false, newChatReady: true })).toBe("new_chat");
  });

  it("says why only when neither is possible", () => {
    expect(resolveQuickTerminal({ threadReady: false, newChatReady: false })).toBe("unavailable");
  });
});

describe("New chat terminal readiness", () => {
  it("needs both the New chat composer's starter and the multiplexer's runner, and tells subscribers", () => {
    const listener = vi.fn();
    releases.push(subscribeNewChatTerminalRunner(listener));
    expect(newChatTerminalReady()).toBe(false);
    releases.push(registerNewChatTerminalRunner(() => {}));
    expect(newChatTerminalReady()).toBe(false);
    const releaseStarter = registerNewChatStarter(async () => "thread-1");
    expect(newChatTerminalReady()).toBe(true);
    const calls = listener.mock.calls.length;
    releaseStarter();
    expect(newChatTerminalReady()).toBe(false);
    expect(listener.mock.calls.length).toBeGreaterThan(calls);
  });
});
