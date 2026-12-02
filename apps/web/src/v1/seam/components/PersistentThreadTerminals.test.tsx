// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId } from "@goat/contracts";
import { DEFAULT_RESOLVED_KEYBINDINGS } from "@goat/shared/keybindings";

import { HostClient } from "../../../host/client.ts";
import { demoWorld } from "../../../host/demoWorld.ts";
import { FakeHost } from "../../../host/fakeHost.ts";
import { HostProvider } from "../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../host/outbox.ts";
import { setWebLocaleForTest } from "../../../i18n/index.ts";
import { useTerminalUiStateStore } from "../../terminalUiStateStore";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment";
import { toggleThreadTerminalDrawer, V1ThreadTerminal } from "../goat2/V1ThreadTerminal.tsx";
import {
  PersistentThreadTerminalDrawer,
  PersistentThreadTerminalPanel,
} from "./PersistentThreadTerminals.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const refOf = (id: string) => scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(id));

function makeHostWithRemoteCard(threadId: string, machineName: string) {
  const world = demoWorld();
  const baseThread = world.threads["t-copy"]!;
  world.threads[threadId] = {
    ...baseThread,
    card: {
      ...baseThread.card,
      id: threadId,
      engine: { ...baseThread.card.engine, cwd: "/remote/repo" },
      machine: { nodeId: "peer-linux-01", name: machineName },
    },
  };
  const fake = new FakeHost(world, { connect: "open", now: () => "2026-12-01T00:00:00.000Z" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null });
  return { fake, client };
}

async function waitForCard(client: HostClient, threadId: string): Promise<void> {
  for (let i = 0; i < 40; i += 1) {
    if (client.getSnapshot().state.cards[threadId]) return;
    await act(async () => {
      await new Promise((r) => setTimeout(r, 20));
    });
  }
  throw new Error(`Timed out waiting for card ${threadId}`);
}

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
    await new Promise((r) => setTimeout(r, 25));
  });
}

describe("UX-TERM-REMOTE: remote thread terminal gating", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    setWebLocaleForTest("en");
    if (typeof window.matchMedia !== "function") {
      Object.defineProperty(window, "matchMedia", {
        configurable: true,
        writable: true,
        value: (query: string) => ({
          matches: false,
          media: query,
          onchange: null,
          addListener: () => {},
          removeListener: () => {},
          addEventListener: () => {},
          removeEventListener: () => {},
          dispatchEvent: () => false,
        }),
      });
    }
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    setWebLocaleForTest(null);
    for (const id of ["t-remote-drawer", "t-remote-panel", "t-remote-v1", "t-copy"]) {
      useTerminalUiStateStore.getState().removeTerminalUiState(refOf(id));
    }
  });

  it("PersistentThreadTerminalDrawer never dispatches local terminal RPCs or mounts local PTYs for a remote thread", async () => {
    const threadId = "t-remote-drawer";
    const { fake, client } = makeHostWithRemoteCard(threadId, "Linux Build Box");
    await waitForCard(client, threadId);
    const threadRef = refOf(threadId);
    useTerminalUiStateStore.getState().setTerminalOpen(threadRef, true);

    act(() => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(PersistentThreadTerminalDrawer, {
            threadRef,
            threadId: threadRef.threadId,
            active: true,
            composerHeight: 120,
            launchContext: { cwd: "/remote/repo" },
            splitShortcutLabel: undefined,
            splitVerticalShortcutLabel: undefined,
            newShortcutLabel: undefined,
            closeShortcutLabel: undefined,
            keybindings: DEFAULT_RESOLVED_KEYBINDINGS,
            onAddTerminalContext: vi.fn(),
          }),
        }),
      );
    });
    await flush();

    const terminalFrames = fake.received.filter(
      (f) =>
        f.type === "terminal_list" ||
        f.type === "terminal_open" ||
        f.type === "terminal_close" ||
        f.type === "terminal_write" ||
        f.type === "subscribe_terminal",
    );
    expect(terminalFrames).toEqual([]);
    expect(container.querySelector("[data-thread-terminal-drawer]")).toBeNull();
    const notice = container.querySelector<HTMLElement>("[data-remote-terminal-unavailable]");
    expect(notice).not.toBeNull();
    expect(notice?.textContent).toContain("Linux Build Box");
  });

  it("PersistentThreadTerminalPanel never dispatches local terminal RPCs for a remote thread", async () => {
    const threadId = "t-remote-panel";
    const { fake, client } = makeHostWithRemoteCard(threadId, "GPU Worker");
    await waitForCard(client, threadId);
    const threadRef = refOf(threadId);

    act(() => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(PersistentThreadTerminalPanel, {
            threadRef,
            threadId: threadRef.threadId,
            surface: {
              id: "terminal:1",
              kind: "terminal",
              terminalIds: ["term-1"],
              activeTerminalId: "term-1",
            },
            cwd: "/remote/repo",
            visible: true,
            keybindings: DEFAULT_RESOLVED_KEYBINDINGS,
          }),
        }),
      );
    });
    await flush();

    const terminalFrames = fake.received.filter(
      (f) =>
        f.type === "terminal_list" ||
        f.type === "terminal_open" ||
        f.type === "terminal_close" ||
        f.type === "terminal_write" ||
        f.type === "subscribe_terminal",
    );
    expect(terminalFrames).toEqual([]);
    expect(container.querySelector("[data-thread-terminal-drawer]")).toBeNull();
    const notice = container.querySelector<HTMLElement>("[data-remote-terminal-unavailable]");
    expect(notice).not.toBeNull();
    expect(notice?.textContent).toContain("GPU Worker");
  });

  it("V1ThreadTerminal gates remote threads with a dismissible localized notice and zero local terminal RPCs", async () => {
    const threadId = "t-remote-v1";
    const { fake, client } = makeHostWithRemoteCard(threadId, "Remote Studio");
    await waitForCard(client, threadId);

    act(() => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(V1ThreadTerminal, {
            threadId,
            cwd: "/remote/repo",
          }),
        }),
      );
    });

    act(() => {
      toggleThreadTerminalDrawer(threadId);
    });
    await flush();

    const terminalFrames = fake.received.filter(
      (f) =>
        f.type === "terminal_list" ||
        f.type === "terminal_open" ||
        f.type === "terminal_close" ||
        f.type === "terminal_write" ||
        f.type === "subscribe_terminal",
    );
    expect(terminalFrames).toEqual([]);

    const notices = container.querySelectorAll<HTMLElement>("[data-remote-terminal-unavailable]");
    expect(notices).toHaveLength(1);
    expect(notices[0]?.textContent).toContain("Remote Studio");

    const closeBtn = notices[0]?.querySelector<HTMLButtonElement>("button");
    expect(closeBtn).not.toBeNull();
    act(() => {
      closeBtn?.click();
    });
    expect(container.querySelector("[data-remote-terminal-unavailable]")).toBeNull();
  });

  it("still lists local terminals normally when card.machine is absent", async () => {
    const world = demoWorld();
    const fake = new FakeHost(world, { connect: "open", now: () => "2026-12-01T00:00:00.000Z" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null });
    await waitForCard(client, "t-copy");
    const threadRef = refOf("t-copy");
    useTerminalUiStateStore.getState().setTerminalOpen(threadRef, true);

    act(() => {
      root.render(
        createElement(HostProvider, {
          value: { client, now: () => new Date(), desktop: false, build: null },
          children: createElement(PersistentThreadTerminalDrawer, {
            threadRef,
            threadId: threadRef.threadId,
            active: true,
            composerHeight: 120,
            launchContext: { cwd: world.threads["t-copy"]!.card.engine.cwd },
            splitShortcutLabel: undefined,
            splitVerticalShortcutLabel: undefined,
            newShortcutLabel: undefined,
            closeShortcutLabel: undefined,
            keybindings: DEFAULT_RESOLVED_KEYBINDINGS,
            onAddTerminalContext: vi.fn(),
          }),
        }),
      );
    });
    await flush();

    expect(fake.received.some((f) => f.type === "terminal_list" && f.threadId === "t-copy")).toBe(true);
    expect(container.querySelector("[data-remote-terminal-unavailable]")).toBeNull();
  });
});
