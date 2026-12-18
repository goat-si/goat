// @vitest-environment jsdom
// Owner report 2026-12-18: after a desktop update (a host restart), Bot Home first drew the bots with stand-in values
// (session card titles, faces made from their ids, every bot a member) and then snapped into the configured bots. The
// real host sends every card at once but every bot profile only after its restart recovery, then cards_caught_up
// (crates/goat2-host-ws/src/ws/cards_answer.rs). This wraps the demo FakeHost so its cards answer keeps that order:
// bot profiles and the caught-up marker wait until recover(). Until then Bot Home shows its loading state, never a bot.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App.tsx";
import { preloadWorkspaceRoute } from "../app/workspaceRoutes.tsx";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { demoWorld } from "../host/demoWorld.ts";
import { demoProviderEntries, FakeProviders } from "../host/fakeProviders.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { Transport } from "../host/transport.ts";
import type { HostFrame } from "../host/wire.ts";
import { UiStore } from "../ui-state/uiState.ts";
import { flush, HARNESS_NOW, setUpDom, tearDown, waitFor } from "./botHomeAppHarness.tsx";

vi.setConfig({ testTimeout: 30_000 });

/** The FakeHost, answering a cards subscription as a host in restart recovery does: cards now, bots and the caught-up
 * marker once recover() is called. */
class RecoveringHost implements Transport {
  private recovered = false;
  private readonly held: HostFrame[] = [];
  private readonly listeners = new Set<(frame: HostFrame) => void>();
  private readonly stop: () => void;
  readonly inner: FakeHost;
  /** Every frame the client sent. */
  readonly sent: Array<Parameters<Transport["send"]>[0]> = [];

  constructor(inner: FakeHost) {
    this.inner = inner;
    this.stop = inner.onFrame((frame) => {
      if (!this.recovered && (frame.type === "bot_changed" || frame.type === "bot_work_changed" || frame.type === "cards_caught_up")) {
        this.held.push(frame);
        return;
      }
      for (const listener of [...this.listeners]) listener(frame);
    });
  }

  get state() { return this.inner.state; }
  send(frame: Parameters<Transport["send"]>[0]) { this.sent.push(frame); this.inner.send(frame); }
  onFrame(cb: (frame: HostFrame) => void) { this.listeners.add(cb); return () => { this.listeners.delete(cb); }; }
  onState(cb: Parameters<Transport["onState"]>[0]) { return this.inner.onState(cb); }
  close() { this.stop(); this.inner.close(); }

  /** Sends the held bot profiles that `only` accepts (all by default); the rest, and the caught-up marker, wait. */
  release(only: (frame: HostFrame) => boolean) {
    const kept: HostFrame[] = [];
    for (const frame of this.held.splice(0)) {
      if (frame.type !== "cards_caught_up" && only(frame)) for (const listener of [...this.listeners]) listener(frame);
      else kept.push(frame);
    }
    this.held.push(...kept);
  }

  recover() {
    this.recovered = true;
    for (const frame of this.held.splice(0)) for (const listener of [...this.listeners]) listener(frame);
  }
}

let root: Root | null = null;
let host: RecoveringHost | null = null;
let client: HostClient | null = null;

beforeEach(setUpDom);
afterEach(() => {
  if (root) { const r = root; act(() => r.unmount()); }
  client?.close();
  host?.close();
  root = null; host = null; client = null;
  tearDown();
});

async function mountRestartedHost() {
  const world = demoWorld();
  // The person renamed Reviewer and gave it another face; its session card still carries the title it was made with.
  world.bots = world.bots.map((bot) => bot.botId === "reviewer" ? { ...bot, name: "Code Critic", face: { shape: "cloud", color: "moss", goat: false } } : bot);
  host = new RecoveringHost(new FakeHost({ ...world, providers: new FakeProviders(demoProviderEntries(HARNESS_NOW.toISOString()), undefined, { now: () => HARNESS_NOW.toISOString(), stepMs: 2 }) }));
  client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: null });
  const store = new UiStore({ mode: "bots", botId: "reviewer", sidebarOpen: true, panelOpen: true }, null);
  await preloadWorkspaceRoute(store.get());
  const container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  const r = root;
  const c = client;
  await act(async () => {
    r.render(
      <HostProvider value={{ client: c, desktop: false, build: null, now: () => HARNESS_NOW }}>
        <App ui={store} scene={null} />
      </HostProvider>,
    );
  });
  return { container, host, client: c };
}

describe("Bot Home while a restarted host recovers", () => {
  it("shows the roster loading state, never stand-in bots, until the host sends the configured bots", async () => {
    const { container, host, client } = await mountRestartedHost();
    // Every bot's session card is here; no profile is.
    await waitFor(() => client.getSnapshot().state.cards["t-reviewer"], "the bot session cards");
    await flush(50);
    expect(Object.keys(client.getSnapshot().state.bots)).toEqual([]);
    expect(client.getSnapshot().state.cardsCaughtUp).toBe(false);
    const sidebar = container.querySelector("[data-bot-sidebar]");
    expect(sidebar).not.toBeNull();
    expect(container.querySelector('[data-bot-roster-state="loading"]')).not.toBeNull();
    expect(container.querySelectorAll("[data-bot-row], [data-tile]")).toHaveLength(0);
    // No bot identity anywhere: not the card titles a stand-in row would take, not a header for the selected bot.
    expect(sidebar!.textContent).not.toContain("Reviewer");
    expect(container.textContent).not.toContain("Code Critic");

    await act(async () => { host.recover(); });
    const row = await waitFor(() => container.querySelector<HTMLElement>('[data-bot-row="reviewer"], [data-tile="reviewer"]'), "the configured roster");
    expect(row.textContent).toContain("Code Critic");
    expect(container.querySelector('[data-bot-roster-state="loading"]')).toBeNull();
    expect(container.querySelector("[data-bot-sidebar]")!.textContent).not.toContain("Reviewer");
  });

  it("waits for the selected bot when main's profile arrives first, never opening main's chat in between", async () => {
    const { container, host, client } = await mountRestartedHost();
    await waitFor(() => client.getSnapshot().state.cards["t-reviewer"], "the bot session cards");
    await flush(50);
    // The host sends main first (registry.rs sorts it first), one frame per bot.
    await act(async () => { host.release((frame) => frame.type === "bot_changed" && frame.bot.botId === "main"); });
    await flush(50);
    expect(Object.keys(client.getSnapshot().state.bots)).toEqual(["main"]);
    expect(container.querySelector("[data-bot-chat-column]")).toBeNull();
    expect(container.querySelector('[data-bot-row="reviewer"], [data-tile="reviewer"]')).toBeNull();

    await act(async () => { host.recover(); });
    await waitFor(() => container.querySelector('[data-bot-row="reviewer"], [data-tile="reviewer"]'), "the configured roster");
    await waitFor(() => container.querySelector("[data-bot-chat-column]"), "the selected bot's chat");
    expect(container.textContent).toContain("Code Critic");
    // Main's chat never mounted, so nothing marked it read on open or on leave.
    expect(host.sent.filter((frame) => frame.type === "mark_read" && frame.threadId === "t-main")).toEqual([]);
  });
});
