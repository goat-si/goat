// @vitest-environment jsdom
// Not known is not the same as none, off or refused: what the screens say before the host's answer is there, and while
// the connection is lost. The whole App over the demo host, with single answers held back or refused.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App.tsx";
import { flush, setUpDom, tearDown, waitFor } from "../bot-home/botHomeAppHarness.tsx";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { loadDeferredSurfaces } from "../surfaces.ts";
import { UiStore, type UiState } from "../ui-state/uiState.ts";
import { preloadWorkspaceRoutes } from "./workspaceRoutes.tsx";

vi.setConfig({ testTimeout: 30_000 });
beforeAll(async () => { await preloadWorkspaceRoutes(); await loadDeferredSurfaces(); });
beforeEach(setUpDom);

let root: Root | null = null;
let stop = () => {};
afterEach(() => { act(() => root?.unmount()); root = null; stop(); tearDown(); });

type World = ReturnType<typeof demoWorld>;
interface Wire { emit(frame: HostFrame): void; send(frame: ClientFrame): void }

/** hold: frames of the host kept back until release(). refuse: answers a subscription with an error while it returns text. */
async function mount(ui: Partial<UiState>, options: {
  readonly world?: (world: World) => void;
  readonly hold?: (frame: HostFrame) => boolean;
  readonly refuse?: (frame: ClientFrame) => string | null;
  readonly demo?: string;
  readonly memory?: boolean;
} = {}) {
  const world = demoWorld();
  options.world?.(world);
  const host = new FakeHost(world);
  if (options.memory) host.enableMemoryScene();
  const wire = host as unknown as Wire;
  const emit = wire.emit.bind(host);
  const send = wire.send.bind(host);
  const held: HostFrame[] = [];
  const sent: ClientFrame[] = [];
  let holding = options.hold !== undefined;
  wire.emit = (frame) => { if (holding && options.hold!(frame)) held.push(frame); else emit(frame); };
  wire.send = (frame) => {
    sent.push(frame);
    const message = options.refuse?.(frame) ?? null;
    if (message !== null && "subId" in frame) { queueMicrotask(() => emit({ type: "error", subId: frame.subId, code: "internal", message } as HostFrame)); return; }
    send(frame);
  };
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: options.demo ?? null });
  const store = new UiStore({ mode: "bots", botId: "main", sidebarOpen: true, ...ui }, null);
  const container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  stop = () => { client.close(); host.close(); };
  await act(async () => root!.render(
    <HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-03T12:05:00Z") }}><App ui={store} scene={null} /></HostProvider>,
  ));
  await flush(60);
  return {
    container, host, client, sent, store,
    q: (selector: string) => container.querySelector<HTMLElement>(selector),
    text: () => container.textContent ?? "",
    release: async () => { holding = false; await act(async () => { for (const frame of held.splice(0)) emit(frame); }); await flush(20); },
    drop: async () => { await act(async () => host.drop()); await flush(40); },
  };
}

const PROJECT = { id: "proj-goat", title: "goat", workspaceRoot: "/workspace/goat", defaultModelSelection: null, scripts: [], createdAt: "2026-12-01T00:00:00Z", updatedAt: "2026-12-01T00:00:00Z", deletedAt: null };
const withProjects = (world: World) => { world.projects = [PROJECT] as unknown as NonNullable<World["projects"]>; };
const withForge = (world: World) => { withProjects(world); world.forgePullRequests = { host: "github.com", repository: "goat-si/goat", items: [] } as unknown as NonNullable<World["forgePullRequests"]>; };

describe("Inbox", () => {
  it("keeps what waits in the list while the connection is lost", async () => {
    const app = await mount({ mode: "inbox" }, { demo: "1" });
    const count = () => app.q("[data-inbox-waiting-count]")?.textContent ?? "";
    await waitFor(() => /[1-9]/.test(count()), "the waiting requests");
    const before = count();
    await app.drop();
    expect(count()).toBe(before);
    expect(app.text()).not.toContain("Nothing waiting on you");
    expect(app.q("[data-inbox-empty]")).toBeNull();
  });
});

describe("projects", () => {
  const hold = (frame: HostFrame) => frame.type === "projects";

  it("Pull requests says No projects only after the list arrived", async () => {
    const app = await mount({ mode: "pulls" }, { hold, world: (world) => { withForge(world); world.projects = []; } });
    await waitFor(() => app.q("[data-pulls-screen]"), "the pull requests");
    expect(app.q("[data-pulls-no-projects]")).toBeNull();
    expect(app.q("[data-pulls-sidebar-projects-empty]")).toBeNull();
    await app.release();
    await waitFor(() => app.q("[data-pulls-no-projects]"), "the answer");
    expect(app.q("[data-pulls-sidebar-projects-empty]")).not.toBeNull();
  });

  it("Projects and Git says No projects only after the list arrived", async () => {
    const app = await mount({ mode: "settings", settingsPath: "/settings/projects-git" }, { hold, world: withProjects });
    await waitFor(() => app.q("[data-projects-list-card]"), "the projects card");
    expect(app.q("[data-projects-empty-add]")).toBeNull();
    await app.drop();
    expect(app.q("[data-projects-empty-add]")).toBeNull();
    expect(app.q("[data-projects-offline]")?.textContent).toContain("Not connected to the host");
  });

  it("a refused list offers Retry on both pages, and Retry brings it", async () => {
    let refused = true;
    const app = await mount({ mode: "settings", settingsPath: "/settings/projects-git" }, { world: withForge, refuse: (frame) => refused && frame.type === "subscribe_projects" ? "The project store is busy." : null });
    await waitFor(() => app.q("[data-projects-retry]"), "Retry in Settings");
    await act(async () => app.store.set({ mode: "pulls" }));
    await waitFor(() => app.text().includes("The project store is busy."), "the refusal in Pull requests");
    refused = false;
    await act(async () => app.q("[data-pulls-projects-retry]")!.click());
    await waitFor(() => app.q("[data-pulls-sidebar-project='proj-goat']"), "the project after Retry");
    expect(app.text()).not.toContain("The project store is busy.");
  });
});

describe("Pull requests without a connection", () => {
  it("names the lost connection, and Forge only when the host said it has none", async () => {
    const app = await mount({ mode: "pulls" }, { world: (world) => { withProjects(world); } });
    await waitFor(() => app.q("[data-pulls-unavailable]"), "the host's own answer");
    await app.drop();
    expect(app.text()).not.toContain("Forge integration is not enabled");
    expect(app.q("[data-pulls-offline]")?.textContent).toContain("Not connected to the host");
  });
});

describe("Bot home", () => {
  it("says that bots load until the host names its bots, never that a thread takes no input", async () => {
    const app = await mount({}, { hold: (frame) => frame.type === "host_status" || frame.type === "bot_changed" || frame.type === "card_changed" || frame.type === "cards_caught_up" });
    expect(app.text()).not.toContain("cannot accept input");
    expect(app.text()).toContain("Loading bots");
  });

  it("a chat that cannot be read says so and Retry reads it again", async () => {
    let refused = true;
    const app = await mount({ botId: "reviewer" }, { refuse: (frame) => refused && frame.type === "subscribe_thread" && frame.threadId === "t-reviewer" ? "The log is locked." : null });
    const strip = await waitFor(() => app.q("[data-thread-subscription-error]"), "the failed read");
    expect(strip.querySelector("[role=alert]")?.textContent).toContain("This chat could not be loaded. The log is locked.");
    refused = false;
    await act(async () => strip.querySelector("button")!.click());
    await waitFor(() => app.q("[data-thread-subscription-error]") === null, "the chat after Retry");
    expect(app.sent.filter((frame) => frame.type === "subscribe_thread" && frame.threadId === "t-reviewer").length).toBeGreaterThan(1);
  });
});

describe("Memory", () => {
  it("a failed load offers Try again, which brings the page", async () => {
    let refused = true;
    const app = await mount({ mode: "settings", settingsPath: "/settings/memory" }, { memory: true, refuse: (frame) => refused && frame.type === "subscribe_memory" ? "The memory folder is locked." : null });
    await waitFor(() => app.q("[data-memory-unavailable]"), "the failed load");
    refused = false;
    await act(async () => app.q("[data-memory-retry]")!.click());
    await waitFor(() => app.q("[data-memory-unavailable]") === null, "the page after Try again");
    expect(app.sent.filter((frame) => frame.type === "subscribe_memory").length).toBeGreaterThan(1);
  });
});

describe("Routines", () => {
  it("shows counts only of an answered list", async () => {
    const app = await mount({ mode: "routines" }, { hold: (frame) => frame.type === "command_result" });
    await waitFor(() => app.q("[data-routines-sidebar-loading]"), "the loading list");
    const counts = () => [...app.container.querySelectorAll("[data-routines-sidebar-count]")].map((el) => el.textContent);
    expect(counts()).toEqual(["", "", "", ""]);
  });
});

describe("a refused device", () => {
  it("says why that can be and lets the person try again", async () => {
    const app = await mount({});
    const reconnect = vi.spyOn(HostClient.prototype, "reconnectNow");
    await act(async () => (app.client as unknown as { onRefusal(reason: string): void }).onRefusal("authentication"));
    await flush(20);
    const refused = app.q("[data-device-refused]")!;
    expect(refused.textContent).toContain("GOAT did not accept this device.");
    expect(refused.textContent).toContain("add this device again");
    await act(async () => app.q("[data-device-refused-retry]")!.click());
    expect(reconnect).toHaveBeenCalledTimes(1);
  });
});
