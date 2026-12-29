// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import type { HostSnapshot } from "@goat2/client";
import { HostProvider } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import { ProvidersProvider } from "../providers/context.tsx";
import type { HostProviderPort } from "../providers/hostProviderPort.ts";
import { V1ThreadComposer } from "./V1ThreadComposer.tsx";
import { __resetComposerDraftStoreForTests } from "./composerDraftStore.ts";
import { __resetPromptHistoryForTests } from "./composerPromptHistory.ts";
import { __resetPromptStashForTests } from "./promptStashStore.ts";
import { __resetComposerStatusSheetForTests } from "./composerStatusSheet.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  window.localStorage.clear();
  __resetComposerDraftStoreForTests();
  __resetPromptHistoryForTests();
  __resetPromptStashForTests();
  __resetComposerStatusSheetForTests();

  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      configurable: true,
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

  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.restoreAllMocks();
});

describe("V1ThreadComposer Aside built-in quota suppression", () => {
  it("never renders Quota reached pill for Aside (primary, numbered, or named) even when an older host reports Free · Weekly at 100%", () => {
    const asideWindow = {
      id: "weekly",
      kind: "weekly",
      label: "Free · Weekly",
      usedPercent: 100,
      exhausted: true,
      resetsAt: "2027-01-01T00:00:00.000Z",
    };
    const makeAsideEntry = (instanceId: string) => ({
      instanceId,
      driver: "aside",
      enabled: true,
      probe: { installed: true, status: "ready", auth: { status: "authenticated" }, models: [], checkedAt: "2026-12-29T00:00:00Z" },
      usage: {
        providerInstanceId: instanceId,
        checkedAt: "2026-12-29T00:00:00Z",
        windows: [asideWindow],
      },
    }) as unknown as ServerProviderEntry;
    const entries: ServerProviderEntry[] = [
      makeAsideEntry("aside"),
      makeAsideEntry("aside-2"),
      makeAsideEntry("aside-work"),
      {
        instanceId: "codex",
        driver: "codex",
        enabled: true,
        probe: { installed: true, status: "ready", auth: { status: "authenticated" }, models: [], checkedAt: "2026-12-29T00:00:00Z" },
        usage: {
          providerInstanceId: "codex",
          checkedAt: "2026-12-29T00:00:00Z",
          windows: [{
            id: "weekly",
            kind: "weekly",
            label: "Weekly",
            usedPercent: 100,
            exhausted: true,
            resetsAt: "2027-01-01T00:00:00.000Z",
          }],
        },
      } as unknown as ServerProviderEntry,
    ];
    const port = {
      subscribe: (listener: (list: ServerProviderEntry[]) => void) => { listener(entries); return () => {}; },
      onRefused: () => () => {},
      watchState: (listener: (state: { status: "live" }) => void) => { listener({ status: "live" }); return () => {}; },
      call: vi.fn(),
      dispose: vi.fn(),
    } as unknown as HostProviderPort;

    const makeCard = (instanceId: string, model: string): ThreadCard => ({
      id: `t-${instanceId}`,
      kind: "user",
      botId: null,
      title: `Thread ${instanceId}`,
      projectId: "proj-1",
      parent: null,
      engine: {
        providerInstanceId: instanceId,
        modelSelection: { instanceId, model },
        runtimeMode: "full-access",
        cwd: "/repo",
      },
      status: "idle",
      needsYou: null,
      latestAnswerExcerpt: null,
      archivedAt: null,
      updatedAt: "2026-12-29T00:00:00Z",
      appliedSeq: 1,
    }) as unknown as ThreadCard;

    const snapshot = {
      connection: "open",
      everConnected: true,
      fromCache: false,
      outbox: [],
      demo: null,
      state: {
        cards: {
          "t-aside": makeCard("aside", "anthropic/claude-opus-5-6"),
          "t-aside-2": makeCard("aside-2", "anthropic/claude-opus-5-6"),
          "t-aside-work": makeCard("aside-work", "anthropic/claude-opus-5-6"),
          "t-codex": makeCard("codex", "gpt-6-luna"),
        },
        bots: {},
        threads: {},
      },
    } as unknown as HostSnapshot;
    const fakeClient = {
      getSnapshot: () => snapshot,
      subscribe: () => () => {},
      watchSettings: () => () => {},
      setDocumentHidden: () => {},
    } as unknown as HostClient;

    const renderThread = (threadId: string, providerInstanceId: string, providerDriver: string) =>
      act(() =>
        root.render(
          createElement(HostProvider, {
            value: { client: fakeClient, now: () => new Date(), desktop: false, build: null },
            children: createElement(ProvidersProvider, {
              port,
              children: createElement(V1ThreadComposer, {
                variant: "thread",
                dropTargetKey: `thread:${threadId}`,
                providerInstanceId,
                providerDriver,
                runtimeMode: "full-access",
                onRuntimeModeChange: () => {},
                picker: createElement("span"),
                send: createElement("button", { type: "button" }, "Send"),
                input: null,
              }),
            }),
          }),
        ),
      );

    for (const instanceId of ["aside", "aside-2", "aside-work"]) {
      renderThread(`t-${instanceId}`, instanceId, "aside");
      expect(host.querySelector("[data-composer-usage-chip]")).toBeNull();
    }

    renderThread("t-codex", "codex", "codex");
    const codexChip = host.querySelector('[data-composer-usage-chip="exhausted"]');
    expect(codexChip).not.toBeNull();
    expect(codexChip?.textContent).toContain("Quota reached");
  });
});
