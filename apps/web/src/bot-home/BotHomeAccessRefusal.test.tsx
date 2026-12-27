// @vitest-environment jsdom
// P1-01.5 (GOAT 1 #3472, #3473): when the host refuses this device (authentication or permission), the Bot messages and
// roster previews it showed from the cache leave the screen at once, and stay gone after a restart, offline too, until
// the host accepts this device again. GOAT 1: a computer blocked for authentication or permission is unreadable for
// GOAT Bot (v1 useGoatBotComputerReadable.ts:16-80); the phone purges what it kept for it (v1 keptPerComputerStore.ts
// refuseConnection) and a refusal holds until the next connection (v1 useKeptPerComputer.ts:98-135).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App.tsx";
import { HostClient } from "../host/client.ts";
import { localStorageCache } from "../host/client/cache.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { demoProviderEntries, FakeProviders } from "../host/fakeProviders.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport, type AccessRefusal, type ConnectionState, type Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { UiStore } from "../ui-state/uiState.ts";
import { HARNESS_NOW, setUpDom, waitFor } from "./botHomeAppHarness.tsx";

vi.setConfig({ testTimeout: 30_000 });

// The Reviewer's own question, from its thread's lines (the needs-you dock above the composer shows it).
const TRANSCRIPT = "It loads the Antigravity model list per account";
const MESSAGE = "Merge PR #7712 into main?";
const PREVIEW = "Your call on #7712";
const REFUSED = "GOAT did not accept this device.";

/** The demo host behind a connection that the host can refuse, as the ticket endpoint's 401/403 does. */
class RefusableHost implements Transport {
  state: ConnectionState;
  private readonly inner: Transport;
  private readonly states = new Set<(s: ConnectionState) => void>();
  private readonly refusals = new Set<(reason: AccessRefusal) => void>();
  constructor(inner: Transport) {
    this.inner = inner;
    this.state = inner.state;
    inner.onState((s) => this.setState(s));
  }
  send(frame: ClientFrame) { this.inner.send(frame); }
  onFrame(cb: (f: HostFrame) => void) { return this.inner.onFrame((f) => { if (this.state === "open") cb(f); }); }
  onState(cb: (s: ConnectionState) => void) { this.states.add(cb); return () => { this.states.delete(cb); }; }
  onRefusal(cb: (reason: AccessRefusal) => void) { this.refusals.add(cb); return () => { this.refusals.delete(cb); }; }
  refuse(reason: AccessRefusal) {
    for (const cb of this.refusals) cb(reason);
    this.setState("closed");
  }
  /** The connection drops with no refusal (the host quit, the network went away). */
  drop() { this.setState("closed"); }
  close() { this.inner.close(); }
  private setState(s: ConnectionState) { this.state = s; for (const cb of this.states) cb(s); }
}

let mounted: { root: Root; container: HTMLDivElement; client: HostClient } | null = null;

async function mountApp(transport: Transport) {
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: localStorageCache("goat2.cards.v1", 0), demo: null });
  const store = new UiStore({ mode: "bots", botId: "reviewer", sidebarOpen: true, panelOpen: false }, null);
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  mounted = { root, container, client };
  await act(async () => {
    root.render(
      <HostProvider value={{ client, desktop: false, build: null, now: () => HARNESS_NOW }}>
        <App ui={store} scene={null} />
      </HostProvider>,
    );
  });
  return container;
}

function unmountApp() {
  if (!mounted) return;
  const m = mounted;
  act(() => m.root.unmount());
  m.client.close();
  m.container.remove();
  mounted = null;
}

function demoHost() {
  const fake = new FakeHost({ ...demoWorld(), providers: new FakeProviders(demoProviderEntries(HARNESS_NOW.toISOString()), undefined, { now: () => HARNESS_NOW.toISOString(), stepMs: 2 }) });
  return new RefusableHost(fake);
}

/** Connects to the demo host and waits until the Reviewer's chat and roster preview are on screen (and cached). */
async function seeReviewer() {
  const host = demoHost();
  const container = await mountApp(host);
  await waitFor(() => container.textContent?.includes(MESSAGE), "the Reviewer's message");
  await waitFor(() => container.querySelector('[data-bot-row="reviewer"]')?.textContent?.includes(PREVIEW), "the Reviewer's roster preview");
  return { host, container };
}

beforeEach(setUpDom);
afterEach(() => {
  unmountApp();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("a host that refuses this device", () => {
  it.each<AccessRefusal>(["authentication", "permission"])("hides the cached Bot messages and roster previews at once (%s)", async (reason) => {
    const { host, container } = await seeReviewer();
    await act(async () => host.refuse(reason));
    // At once for a person: within the next frames, never waiting for a reconnect.
    await waitFor(() => !container.textContent?.includes(PREVIEW), "the roster previews to leave", 500);
    expect(container.textContent).not.toContain(MESSAGE);
    expect(container.textContent).not.toContain(PREVIEW);
    expect(container.textContent).toContain(REFUSED);
  });

  it("keeps them hidden after a restart while offline (#3473)", async () => {
    const { host } = await seeReviewer();
    await act(async () => host.refuse("authentication"));
    unmountApp();

    const container = await mountApp(new OfflineTransport());
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 50)); });
    expect(container.textContent).not.toContain(MESSAGE);
    expect(container.textContent).not.toContain(PREVIEW);
    expect(container.textContent).toContain(REFUSED);
  });

  it("shows the host's Bot again once it accepts this device, and forgets the refusal", async () => {
    const { host } = await seeReviewer();
    await act(async () => host.refuse("permission"));
    unmountApp();

    const container = await mountApp(demoHost());
    await waitFor(() => container.textContent?.includes(MESSAGE), "the Reviewer's message from the accepting host");
    expect(container.textContent).not.toContain(REFUSED);
    unmountApp();
    // Accepted since: an offline restart shows the cached chat again.
    const offline = await mountApp(new OfflineTransport());
    await waitFor(() => offline.textContent?.includes(PREVIEW), "the cached transcript after acceptance");
    expect(JSON.stringify(mounted?.client.getSnapshot().state.threads["t-reviewer"]?.lines)).toContain(TRANSCRIPT);
    expect(offline.textContent).not.toContain(MESSAGE);
  });

  it("a dropped connection is no refusal: the cached chat stays, also after an offline restart (guard)", async () => {
    const { host, container } = await seeReviewer();
    await act(async () => host.drop());
    expect(container.textContent).toContain(PREVIEW);
    expect(container.textContent).not.toContain(MESSAGE);
    expect(container.textContent).not.toContain(REFUSED);
    unmountApp();
    const offline = await mountApp(new OfflineTransport());
    await waitFor(() => offline.textContent?.includes(PREVIEW), "the cached transcript offline");
    expect(JSON.stringify(mounted?.client.getSnapshot().state.threads["t-reviewer"]?.lines)).toContain(TRANSCRIPT);
    expect(offline.textContent).not.toContain(MESSAGE);
    expect(offline.textContent).not.toContain(REFUSED);
  });
});
