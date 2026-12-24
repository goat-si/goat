// @vitest-environment jsdom
import { DeferredLinkPullRequestDialog } from "../forge/deferredLinkPullRequestDialog.tsx";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi, beforeAll } from "vitest";
import type { ClientFrame, HostFrame, ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { openCommandPalette } from "../commandPaletteBus";
import { installForgePort } from "../forge/forgePort.ts";
import { createTestForgePort } from "../forge/forgeUi.fixtures.ts";
import {
  holdThreadPrDiscovery,
  isThreadPrDiscoveryHeld,
  resetThreadPrDiscoveryHoldForTests,
} from "../forge/threadPrDiscoveryHold.ts";
import { clearPalettePortStateForTests } from "./palettePort";
import { V1CommandPalette, type V1CommandPaletteProps } from "./V1CommandPalette";
import { OpenCommandPaletteDialog } from "../components/CommandPalette";
// The surface is a deferred chunk (Perf-R6): load it once so the test renders it synchronously.
beforeAll(() => OpenCommandPaletteDialog.preload(), 30_000);

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
// jsdom has no Web Animations; Base UI's scroll area in the dialog panel asks for them.
if (typeof Element.prototype.getAnimations !== "function") {
  Element.prototype.getAnimations = () => [];
}

const CARD = {
  id: "t1",
  kind: "user",
  botId: null,
  title: "Fix the parser",
  projectId: null,
  parent: null,
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-6" }, runtimeMode: "full-access", cwd: "/repo" },
  engineRef: null,
  status: "idle",
  needsYou: null,
  latestAnswerExcerpt: "",
  children: { running: 0, total: 0 },
  followUpMode: "followup",
  archivedAt: null,
  updatedAt: "2026-12-04T00:00:00.000Z",
  epoch: "e1",
  appliedSeq: 1,
  cardSeq: 1,
} as unknown as ThreadCard;

function makeHarness() {
  const sent: ClientFrame[] = [];
  let frameCb: ((frame: HostFrame) => void) | null = null;
  let stateCb: ((state: ConnectionState) => void) | null = null;
  const transport: Transport = {
    send(frame: ClientFrame) { sent.push(frame); },
    onFrame(cb: Parameters<Transport["onFrame"]>[0]) { frameCb = cb; return () => { frameCb = null; }; },
    onState(cb: Parameters<Transport["onState"]>[0]) { stateCb = cb; return () => { stateCb = null; }; },
    close() {},
  } as unknown as Transport;
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
  return { client, sent, open: () => stateCb?.("open"), emit: (frame: HostFrame) => frameCb?.(frame) };
}

function setupJsdom(): void {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: vi.fn(() => ({ matches: false, media: "", onchange: null, addEventListener: vi.fn(), removeEventListener: vi.fn(), addListener: vi.fn(), removeListener: vi.fn(), dispatchEvent: vi.fn() })),
  });
  Object.defineProperty(navigator, "platform", { configurable: true, value: "MacIntel" });
  const measureHeight = (el: Element) => (typeof el.className === "string" && el.className.includes("overflow-x-hidden") ? 800 : 36);
  Object.defineProperty(HTMLElement.prototype, "clientHeight", { configurable: true, get() { return measureHeight(this); } });
  Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, value: 520 });
  Object.defineProperty(HTMLElement.prototype, "offsetHeight", { configurable: true, get() { return measureHeight(this); } });
  Object.defineProperty(HTMLElement.prototype, "offsetWidth", { configurable: true, value: 520 });
  HTMLElement.prototype.getBoundingClientRect = function () {
    const h = measureHeight(this);
    return { width: 520, height: h, top: 0, left: 0, right: 520, bottom: h, x: 0, y: 0, toJSON: () => ({}) } as DOMRect;
  };
  (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = class {
    private cb: ResizeObserverCallback;
    constructor(cb: ResizeObserverCallback) { this.cb = cb; }
    observe(target: Element) {
      const h = measureHeight(target);
      this.cb([{ target, contentRect: { width: 520, height: h, top: 0, left: 0, right: 520, bottom: h, x: 0, y: 0, toJSON: () => ({}) }, borderBoxSize: [{ blockSize: h, inlineSize: 520 }], contentBoxSize: [{ blockSize: h, inlineSize: 520 }], devicePixelContentBoxSize: [{ blockSize: h, inlineSize: 520 }] } as unknown as ResizeObserverEntry], this as unknown as ResizeObserver);
    }
    unobserve() {}
    disconnect() {}
  };
}

async function flush(): Promise<void> {
  await act(async () => { await Promise.resolve(); await Promise.resolve(); await Promise.resolve(); });
}

function typeInto(input: HTMLInputElement, value: string): void {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function paletteProps(): V1CommandPaletteProps {
  return {
    browse: async () => ({ entries: [], root: "/repo" } as never),
    openProjectFolder: async () => ({ project: null, created: false } as never),
    cards: () => ({ t1: CARD }),
    openThread: () => {},
    openNewThread: () => {},
    openBot: () => {},
    projectsUnavailable: () => null,
    searcher: null,
    connected: true,
    bots: [],
    cwd: "/repo",
    activeThreadId: "t1",
  };
}

const linkOption = () =>
  [...document.body.querySelectorAll<HTMLElement>('[role="option"]')].find((el) => el.textContent?.includes("Link pull request to thread"));

describe("Link pull request to thread (v1 LinkPullRequestDialog.tsx @916b5ccc1b2)", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    setupJsdom();
    clearPalettePortStateForTests();
    resetThreadPrDiscoveryHoldForTests();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => { root.unmount(); });
    container.remove();
    installForgePort(null);
    document.body.innerHTML = "";
  });

  it("links a pull request by number from the palette through link_thread_pull_request and refreshes the PR chip", async () => {
    // The app fetches the dialog's chunk once it is idle.
    await DeferredLinkPullRequestDialog.preload();
    const h = makeHarness();
    h.open();
    const listPullRequests = vi.fn(async () => ({ scopeId: "s", host: "github.com", repository: "acme/app", items: [], truncated: false, continues: false }));
    const invalidateThreadPullRequest = vi.fn();
    installForgePort({ ...createTestForgePort({ enabled: true }), listPullRequests, invalidateThreadPullRequest });
    // An earlier unlink on this device held the chip's discovery for this thread; linking again lifts it.
    holdThreadPrDiscovery("t1");
    await act(async () => {
      root.render(createElement(HostProvider, { value: { client: h.client, now: () => new Date(), desktop: false, build: null } } as Parameters<typeof HostProvider>[0], createElement(V1CommandPalette, paletteProps())));
    });
    await act(async () => { openCommandPalette(); });
    await flush();

    const option = linkOption();
    expect(option).toBeDefined();
    await act(async () => { option?.click(); });
    await flush();

    const input = document.body.querySelector<HTMLInputElement>('input[placeholder="Pull request URL or #42"]');
    expect(input).not.toBeNull();
    expect(listPullRequests).toHaveBeenCalledWith(expect.objectContaining({ cwd: "/repo", threadId: "t1" }));
    await act(async () => { typeInto(input!, "#42"); });
    await flush();
    expect(document.body.textContent).toContain("github.com/acme/app #42");

    const linkButton = [...document.body.querySelectorAll<HTMLButtonElement>("button")].find((el) => el.textContent === "Link");
    await act(async () => { linkButton?.click(); });
    await flush();
    const frame = h.sent.find((f) => f.type === "link_thread_pull_request");
    expect(frame).toMatchObject({
      type: "link_thread_pull_request",
      threadId: "t1",
      pullRequest: { host: "github.com", repository: "acme/app", number: 42 },
      url: "https://github.com/acme/app/pull/42",
    });
    if (frame) {
      await act(async () => {
        h.emit({ type: "command_result", reqId: (frame as { reqId: string }).reqId, ok: true, value: {} } as never);
      });
    }
    await flush();
    expect(document.body.querySelector('input[placeholder="Pull request URL or #42"]')).toBeNull();
    expect(invalidateThreadPullRequest).toHaveBeenCalledWith({ threadId: "t1" });
    expect(isThreadPrDiscoveryHeld("t1")).toBe(false);
  });

  it("does not offer linking when the host has no forge", async () => {
    const h = makeHarness();
    h.open();
    installForgePort(createTestForgePort({ enabled: false }));
    await act(async () => {
      root.render(createElement(HostProvider, { value: { client: h.client, now: () => new Date(), desktop: false, build: null } } as Parameters<typeof HostProvider>[0], createElement(V1CommandPalette, paletteProps())));
    });
    await act(async () => { openCommandPalette(); });
    await flush();
    expect([...document.body.querySelectorAll('[role="option"]')].length).toBeGreaterThan(0);
    expect(linkOption()).toBeUndefined();
  });
});

