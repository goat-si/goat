// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  LiveViewControlState,
  LiveViewInputEvent,
  PreviewFrameEvent,
  PreviewFrameSurface,
} from "@goat2/contracts-rs";
import { HostProvider, type HostContextValue } from "../../../../host/HostProvider.tsx";
import { HostClient } from "../../../../host/client.ts";
import { memoryStorage } from "../../../../host/outbox.ts";
import { emptyState, emptyThread } from "../../../../host/store.ts";
import { item, line } from "../../../../host/fakeHost.ts";
import { threadKey } from "../../../../host/threadIdentity.ts";
import type { ConnectionState, Transport } from "../../../../host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../../../../host/wire.ts";
import { thread_card__example } from "../../../../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { PreviewSessionCards, type PreviewCard } from "./PreviewSessionStack.tsx";
import { collectRemoteThreadPreviewCards, useComputerUseSessions } from "./useComputerUseSessions.ts";
import { useAgentBrowserSessions } from "./agentBrowserSessions.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const SAMPLE_JPEG_B64 = "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/wAALCAABAAEBAREA/8QAFAABAAAAAAAAAAAAAAAAAAAACf/EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEAAD8AVN//2Q==";

class ScriptedTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  send(frame: ClientFrame) {
    this.sent.push(frame);
  }
  onFrame(cb: (f: HostFrame) => void) {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }
  onState() {
    return () => {};
  }
  emit(frame: HostFrame) {
    for (const cb of this.frameCbs) cb(frame);
  }
  close() {}
}

describe("S5 Web desktop live-view parity", () => {
  let container: HTMLDivElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    Object.defineProperty(document, "visibilityState", { value: "visible", configurable: true });
    vi.restoreAllMocks();
  });

  function makeMockClient() {
    const subs: Array<{
      readonly input: Record<string, unknown>;
      readonly cb: (event: PreviewFrameEvent) => void;
      readonly unsub: ReturnType<typeof vi.fn>;
    }> = [];
    const controlListeners = new Set<(control: LiveViewControlState) => void>();
    const takeLiveViewControl = vi.fn(async (input: { threadId: string; surface: PreviewFrameSurface; tabId?: string }) => ({
      type: "command_result" as const,
      reqId: "req-take",
      ok: true,
      value: {
        liveViewControl: {
          threadId: input.threadId.includes("::") ? input.threadId.split("::")[1] : input.threadId,
          surface: input.surface,
          ...(input.tabId ? { tabId: input.tabId } : {}),
          controller: "you" as const,
          canOperate: true,
          generation: 1,
          viewportWidth: 1000,
          viewportHeight: 500,
        },
      },
    }));
    const releaseLiveViewControl = vi.fn(async () => ({
      type: "command_result" as const,
      reqId: "req-rel",
      ok: true,
    }));
    const sendLiveViewInput = vi.fn(async (_input: { event: LiveViewInputEvent }) => ({
      type: "command_result" as const,
      reqId: "req-in",
      ok: true,
      value: { liveViewInput: { editable: false } },
    }));
    let disconnectEpoch = 0;
    const listeners = new Set<() => void>();
    const client = {
      setDocumentHidden: () => {},
      getSnapshot: () => ({ state: emptyState(), connection: "open" as const }),
      subscribe: (fn: () => void) => {
        listeners.add(fn);
        return () => listeners.delete(fn);
      },
      getPreviewDisconnectEpoch: () => disconnectEpoch,
      supportsRemotePreview: () => true,
      subscribePreviewFrames: vi.fn((input: Record<string, unknown>, cb: (event: PreviewFrameEvent) => void) => {
        const unsub = vi.fn();
        subs.push({ input, cb, unsub });
        return unsub;
      }),
      subscribeLiveViewControlChanged: (cb: (control: LiveViewControlState) => void) => {
        controlListeners.add(cb);
        return () => controlListeners.delete(cb);
      },
      takeLiveViewControl,
      releaseLiveViewControl,
      sendLiveViewInput,
    };
    return {
      client,
      subs,
      controlListeners,
      takeLiveViewControl,
      releaseLiveViewControl,
      sendLiveViewInput,
      bumpDisconnect: () => {
        disconnectEpoch += 1;
        for (const fn of listeners) fn();
      },
    };
  }

  it("collects remote-machine browser & desktop preview cards with machine ref (Rule 5)", () => {
    const machine = { nodeId: "peer-studio", name: "Mac Studio" };
    const key = threadKey("thr-r1", machine);
    const at = "2026-12-06T00:00:00.000Z";
    const card = {
      ...thread_card__example,
      id: "thr-r1",
      title: "Remote work",
      activeRunId: "run-1",
      archivedAt: null,
      fenced: null,
      machine,
    } as unknown as ThreadCard;
    const call = item("thr-r1", "run-1", "c1", at, {
      type: "dynamic_tool",
      toolName: "goat_screen_run",
      outputMeta: {
        screenRun: {
          targets: [
            { kind: "tab", label: "example.com" },
            { kind: "app", label: "TextEdit", bundleId: "com.apple.TextEdit" },
          ],
        },
      },
    });
    const view = {
      ...emptyThread("thr-r1", machine),
      lines: [line(1, at, { type: "item.completed", runId: "run-1", engineLocator: null, item: call })],
    };
    const cards = collectRemoteThreadPreviewCards(card, view, key, Date.parse(at) + 1_000);
    expect(cards).toHaveLength(2);
    expect(cards.find((c) => c.kind === "browser")).toMatchObject({ threadId: key, machine, target: "example.com" });
    expect(cards.find((c) => c.kind === "desktop")).toMatchObject({
      threadId: key,
      machine,
      target: "TextEdit",
      bundleId: "com.apple.TextEdit",
    });
  });

  it("enforces Rule 5 on remote cards (masked until opened, 0 subs before open, re-mask & release on blur) and Rule 4 interactive takeover", async () => {
    const mock = makeMockClient();
    const machine = { nodeId: "peer-studio", name: "Mac Studio" };
    const remoteCard: PreviewCard = {
      id: "remote-browser-1",
      threadId: threadKey("thr-r1", machine),
      machine,
      target: "example.com",
      thread: "Remote browsing",
      status: "working",
      kind: "browser",
      tabId: "tab-7",
    };

    await act(async () => {
      root.render(
        <HostProvider value={{ client: mock.client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
          <PreviewSessionCards
            cards={[remoteCard]}
            stopped={false}
            onStop={() => {}}
            onTakeOver={() => {}}
            onResume={() => {}}
          />
        </HostProvider>,
      );
    });

    // Rule 5: masked by default, ZERO subscribe_preview_frames sent!
    expect(container.querySelector('[data-remote-preview-mask="true"]')).not.toBeNull();
    expect(container.textContent).toContain("Mac Studio");
    expect(mock.client.subscribePreviewFrames).toHaveBeenCalledTimes(0);

    // Explicitly click "Open live view" -> subscribes with surface="browser", machine, tabId
    const openBtn = container.querySelector<HTMLButtonElement>('[data-remote-preview-open="true"]');
    expect(openBtn).not.toBeNull();
    await act(async () => {
      openBtn?.click();
    });
    expect(mock.client.subscribePreviewFrames).toHaveBeenCalledTimes(1);
    expect(mock.subs[0]?.input).toMatchObject({
      threadId: remoteCard.threadId,
      machine,
      surface: "browser",
      tabId: "tab-7",
    });

    // Emit a live redacted frame -> renders frame + read-only "Watching live" + "Take control"
    await act(async () => {
      mock.subs[0]?.cb({
        type: "frame",
        seq: 1,
        capturedAt: 1000,
        mime: "image/jpeg",
        width: 800,
        height: 400,
        viewportWidth: 1000,
        viewportHeight: 500,
        data: SAMPLE_JPEG_B64,
      });
    });
    expect(container.querySelector('img[data-live-frame="true"]')).not.toBeNull();
    expect(container.querySelector('[data-live-view-controlling="false"]')).not.toBeNull();

    // Click "Take control" -> switches to persistent "You are controlling" + "Give back"
    const takeBtn = container.querySelector<HTMLButtonElement>('[data-live-view-take-control="true"]');
    expect(takeBtn).not.toBeNull();
    await act(async () => {
      takeBtn?.click();
    });
    expect(mock.takeLiveViewControl).toHaveBeenCalledTimes(1);
    expect(container.querySelector('[data-live-view-controlling="true"]')?.textContent).toContain("You are controlling");
    expect(container.querySelector('[data-live-view-give-back="true"]')).not.toBeNull();

    // Dispatch pointer + key + IME text -> sent over sendLiveViewInput with bounded coords
    const surface = container.querySelector<HTMLDivElement>('[data-live-view-interactive="true"]');
    expect(surface).not.toBeNull();
    // Surface lives directly inside the fitted screen box so pointer coords map 1:1 with zero letterbox skew.
    expect(surface?.closest('[data-fitted-screen="true"]')).not.toBeNull();
    if (surface) {
      vi.spyOn(surface, "getBoundingClientRect").mockReturnValue({
        left: 0,
        top: 0,
        width: 500,
        height: 250,
        right: 500,
        bottom: 250,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      });
    }
    await act(async () => {
      surface?.dispatchEvent(new MouseEvent("pointerdown", { clientX: 250, clientY: 125, button: 0, buttons: 1, bubbles: true }));
      surface?.dispatchEvent(new KeyboardEvent("keydown", { key: "a", code: "KeyA", keyCode: 65, bubbles: true }));
      surface?.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", code: "Enter", keyCode: 13, bubbles: true }));
      surface?.dispatchEvent(new CompositionEvent("compositionend", { data: "안녕", bubbles: true }));
    });
    expect(mock.sendLiveViewInput).toHaveBeenCalledTimes(4);
    expect(mock.sendLiveViewInput.mock.calls[0]?.[0]).toMatchObject({
      event: { type: "mouse", action: "down", x: 500, y: 250, button: "left" },
    });
    expect(mock.sendLiveViewInput.mock.calls[1]?.[0]).toMatchObject({
      event: { type: "key", action: "down", key: "a", code: "KeyA", text: "a" },
    });
    expect(mock.sendLiveViewInput.mock.calls[2]?.[0]).toMatchObject({
      event: { type: "key", action: "down", key: "Enter", code: "Enter", text: "\r" },
    });
    expect(mock.sendLiveViewInput.mock.calls[3]?.[0]).toMatchObject({
      event: { type: "text", text: "안녕" },
    });

    // P1-3: hidden editable IME textarea mounts while controlling; Cmd+V is NOT prevented so onPaste runs
    const imeInput = container.querySelector<HTMLTextAreaElement>('[data-live-view-ime-input="true"]');
    expect(imeInput).not.toBeNull();
    const cmdV = new KeyboardEvent("keydown", { key: "v", code: "KeyV", metaKey: true, bubbles: true, cancelable: true });
    await act(async () => {
      imeInput?.dispatchEvent(cmdV);
    });
    expect(cmdV.defaultPrevented).toBe(false);
    expect(mock.sendLiveViewInput).toHaveBeenCalledTimes(4);

    // P1-2: new machine object reference (card_changed) must NOT tear down stream or release control
    const clonedMachineCard: PreviewCard = {
      ...remoteCard,
      machine: { nodeId: "peer-studio", name: "Mac Studio" },
    };
    await act(async () => {
      root.render(
        <HostProvider value={{ client: mock.client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
          <PreviewSessionCards
            cards={[clonedMachineCard]}
            stopped={false}
            onStop={() => {}}
            onTakeOver={() => {}}
            onResume={() => {}}
          />
        </HostProvider>,
      );
    });
    expect(mock.subs[0]?.unsub).toHaveBeenCalledTimes(0);
    expect(mock.releaseLiveViewControl).toHaveBeenCalledTimes(0);
    expect(container.querySelector('[data-live-view-controlling="true"]')).not.toBeNull();

    // Rule 4 + Rule 5: window blur immediately re-masks remote card, unsubscribes, and releases control
    await act(async () => {
      window.dispatchEvent(new Event("blur"));
    });
    expect(container.querySelector('[data-remote-preview-mask="true"]')).not.toBeNull();
    expect(container.querySelector('img[data-live-frame="true"]')).toBeNull();
    expect(mock.subs[0]?.unsub).toHaveBeenCalledTimes(1);
    expect(mock.releaseLiveViewControl).toHaveBeenCalled();
  });

  it("P1-1: never auto-reopens remote card after document hide/show or dockedHidden toggle, and releases control while dockedHidden", async () => {
    const mock = makeMockClient();
    const machine = { nodeId: "peer-studio", name: "Mac Studio" };
    const remoteCard: PreviewCard = {
      id: "remote-hide-1",
      threadId: threadKey("thr-h1", machine),
      machine,
      target: "example.com",
      thread: "Remote hide",
      status: "working",
      kind: "browser",
      tabId: "tab-h1",
    };

    const renderWith = async (dockedHidden: boolean) => {
      await act(async () => {
        root.render(
          <HostProvider value={{ client: mock.client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
            <PreviewSessionCards
              cards={[remoteCard]}
              stopped={false}
              dockedHidden={dockedHidden}
              onStop={() => {}}
              onTakeOver={() => {}}
              onResume={() => {}}
            />
          </HostProvider>,
        );
      });
    };

    await renderWith(false);
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-remote-preview-open="true"]')?.click();
    });
    expect(mock.client.subscribePreviewFrames).toHaveBeenCalledTimes(1);

    // Document hide -> re-masks & unsubscribes; returning to visible MUST stay masked (no auto-reopen)
    Object.defineProperty(document, "visibilityState", { value: "hidden", configurable: true });
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(container.querySelector('[data-remote-preview-mask="true"]')).not.toBeNull();
    expect(mock.subs[0]?.unsub).toHaveBeenCalledTimes(1);

    Object.defineProperty(document, "visibilityState", { value: "visible", configurable: true });
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(container.querySelector('[data-remote-preview-mask="true"]')).not.toBeNull();
    expect(mock.client.subscribePreviewFrames).toHaveBeenCalledTimes(1);

    // Re-open explicitly, claim control, then dockedHidden=true -> unsubscribes & releases control; dockedHidden=false stays masked
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-remote-preview-open="true"]')?.click();
    });
    expect(mock.client.subscribePreviewFrames).toHaveBeenCalledTimes(2);
    await act(async () => {
      mock.subs[1]?.cb({
        type: "frame",
        seq: 1,
        capturedAt: 1000,
        mime: "image/jpeg",
        width: 800,
        height: 400,
        viewportWidth: 1000,
        viewportHeight: 500,
        data: SAMPLE_JPEG_B64,
      });
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-live-view-take-control="true"]')?.click();
    });
    expect(container.querySelector('[data-live-view-controlling="true"]')).not.toBeNull();

    await renderWith(true);
    expect(mock.subs[1]?.unsub).toHaveBeenCalledTimes(1);
    expect(mock.releaseLiveViewControl).toHaveBeenCalledTimes(1);
    expect(container.querySelector('[data-remote-preview-mask="true"]')).not.toBeNull();

    await renderWith(false);
    expect(container.querySelector('[data-remote-preview-mask="true"]')).not.toBeNull();
    expect(mock.client.subscribePreviewFrames).toHaveBeenCalledTimes(2);
  });

  it("P1-4 & P1-5: hosted local browser card runs 0 preview_frame subs, and remote view lookup never falls back to local card.id", async () => {
    const mock = makeMockClient();
    useAgentBrowserSessions.setState({
      sessions: {
        "local-t1:tab-hosted": {
          key: "local-t1:tab-hosted",
          environmentId: "goat2" as never,
          threadId: "local-t1",
          tabId: "tab-hosted",
          runtimeTabId: "tab-hosted",
          url: "https://example.com",
        } as never,
      },
    });
    const hostedCard: PreviewCard = {
      id: "hosted-browser-1",
      threadId: "local-t1",
      target: "example.com",
      thread: "Local browser",
      status: "working",
      kind: "browser",
      tabId: "tab-hosted",
    };

    try {
      await act(async () => {
        root.render(
          <HostProvider value={{ client: mock.client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
            <PreviewSessionCards
              cards={[hostedCard]}
              stopped={false}
              onStop={() => {}}
              onTakeOver={() => {}}
              onResume={() => {}}
            />
          </HostProvider>,
        );
      });
      // P1-4: hosted Electron webview fallback must NOT start background subscribe_preview_frames capture
      expect(mock.client.subscribePreviewFrames).toHaveBeenCalledTimes(0);
    } finally {
      useAgentBrowserSessions.setState({ sessions: {} });
    }

    // P1-5: remote thread with unloaded remote view must NOT fall back to local st.threads[card.id]
    const machine = { nodeId: "peer-studio", name: "Mac Studio" };
    const rKey = threadKey("shared-id", machine);
    const at = new Date().toISOString();
    const localCall = item("shared-id", "run-1", "c1", at, {
      type: "dynamic_tool",
      toolName: "goat_screen_run",
      outputMeta: { screenRun: { targets: [{ kind: "app", label: "LocalNotes", bundleId: "com.apple.Notes" }] } },
    });
    const state = {
      ...emptyState(),
      cards: {
        [rKey]: {
          ...thread_card__example,
          id: "shared-id",
          title: "Remote thread",
          activeRunId: "run-1",
          archivedAt: null,
          fenced: null,
          machine,
        } as unknown as ThreadCard,
      },
      threads: {
        // Only local raw id view exists; machine-scoped remote view `rKey` is absent
        "shared-id": {
          ...emptyThread("shared-id"),
          lines: [line(1, at, { type: "item.completed", runId: "run-1", engineLocator: null, item: localCall })],
        },
      },
    };
    const collisionClient = {
      ...mock.client,
      getSnapshot: () => ({ state, connection: "open" as const }),
      watchThread: () => () => {},
      subscribeAgentCursor: () => () => {},
      subscribeAgentCursorReset: () => () => {},
    };
    let observedCards: readonly PreviewCard[] = [];
    function Probe() {
      const { cards } = useComputerUseSessions({ threadId: rKey });
      observedCards = cards;
      return null;
    }
    await act(async () => {
      root.render(
        <HostProvider value={{ client: collisionClient as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
          <Probe />
        </HostProvider>,
      );
    });
    expect(observedCards).toHaveLength(0);
  });

  it("keeps remote desktop card isolated from local stopComputerUse, releases via Escape without collapsing, and ignores stale generations", async () => {
    const mock = makeMockClient();
    const machine = { nodeId: "peer-studio", name: "Mac Studio" };
    const remoteDesktop: PreviewCard = {
      id: "remote-desktop-1",
      threadId: threadKey("thr-d1", machine),
      machine,
      target: "TextEdit",
      thread: "Remote desktop",
      status: "working",
      kind: "desktop",
      bundleId: "com.apple.TextEdit",
    };

    await act(async () => {
      root.render(
        <HostProvider value={{ client: mock.client as never, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
          <PreviewSessionCards
            cards={[remoteDesktop]}
            stopped={false}
            onStop={() => {}}
            onTakeOver={() => {}}
            onResume={() => {}}
          />
        </HostProvider>,
      );
    });

    // Remote desktop cards must NOT expose the local emergency-stop "Take over" corner button.
    expect(container.querySelector('button[aria-label="Take over"]')).toBeNull();

    // Expand card and open live view, then emit frame and claim control
    const expandBtn = container.querySelector<HTMLButtonElement>('button[aria-expanded="false"]');
    await act(async () => {
      expandBtn?.click();
      container.querySelector<HTMLButtonElement>('[data-remote-preview-open="true"]')?.click();
    });
    expect(container.querySelector('article[data-expanded="true"]')).not.toBeNull();
    await act(async () => {
      mock.subs[0]?.cb({
        type: "frame",
        seq: 1,
        capturedAt: 1000,
        mime: "image/jpeg",
        width: 800,
        height: 400,
        viewportWidth: 1000,
        viewportHeight: 500,
        data: SAMPLE_JPEG_B64,
      });
    });
    await act(async () => {
      container.querySelector<HTMLButtonElement>('[data-live-view-take-control="true"]')?.click();
    });
    expect(container.querySelector('[data-live-view-controlling="true"]')).not.toBeNull();

    // Stale generation=0 push must NOT revoke generation=1 lease
    await act(async () => {
      for (const cb of mock.controlListeners) {
        cb({
          threadId: "thr-d1",
          surface: "desktop",
          controller: "none",
          canOperate: true,
          generation: 0,
        });
      }
    });
    expect(container.querySelector('[data-live-view-controlling="true"]')).not.toBeNull();

    // Pressing Escape while controlling gives back control WITHOUT collapsing the expanded card
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(mock.releaseLiveViewControl).toHaveBeenCalledTimes(1);
    expect(container.querySelector('[data-live-view-controlling="false"]')).not.toBeNull();
    expect(container.querySelector('article[data-expanded="true"]')).not.toBeNull();

    // Pressing Escape a second time now collapses the expanded card
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(container.querySelector('article[data-expanded="false"]')).not.toBeNull();
  });

  it("HostClient routes live_view_take_control, live_view_input, and live_view_control_changed for remote threads only with remotePreview", async () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const statusSub = transport.sent.find((f): f is Extract<ClientFrame, { type: "subscribe_host_status" }> => f.type === "subscribe_host_status");
    const machine = { nodeId: "studio-1", name: "Mac Studio" };

    // Before host_status.remotePreview: remote live_view_input refuses without sending
    const refused = await client.sendLiveViewInput({
      threadId: "t-rem",
      machine,
      surface: "desktop",
      event: { type: "text", text: "hello" },
    });
    expect(refused.ok).toBe(false);
    expect(transport.sent.some((f) => f.type === "live_view_input")).toBe(false);

    // Enable remotePreview -> live_view_take_control, live_view_input, and subscribePreviewFrames include machine + surface
    if (statusSub) {
      transport.emit({ type: "host_status", subId: statusSub.subId, remotePreview: true } as unknown as HostFrame);
    }
    const stop = client.subscribePreviewFrames(
      { threadId: "t-rem", machine, surface: "browser", tabId: "tab-9" },
      () => {},
    );
    expect(transport.sent.find((f) => f.type === "subscribe_preview_frames")).toMatchObject({
      threadId: "t-rem",
      machine,
      surface: "browser",
      tabId: "tab-9",
    });

    const receivedControl: LiveViewControlState[] = [];
    const unsubCtrl = client.subscribeLiveViewControlChanged((ctrl) => receivedControl.push(ctrl));
    transport.emit({
      type: "live_view_control_changed",
      control: {
        threadId: "t-rem",
        surface: "browser",
        tabId: "tab-9",
        controller: "none",
        canOperate: true,
        generation: 4,
      },
    });
    expect(receivedControl).toHaveLength(1);
    expect(receivedControl[0]?.controller).toBe("none");

    const inputPromise = client.sendLiveViewInput({
      threadId: "t-rem",
      machine,
      surface: "browser",
      tabId: "tab-9",
      event: { type: "text", text: "hi" },
    });
    const sentInput = transport.sent.find((f): f is Extract<ClientFrame, { type: "live_view_input" }> => f.type === "live_view_input");
    expect(sentInput).toMatchObject({ threadId: "t-rem", machine, surface: "browser", tabId: "tab-9" });
    if (sentInput) {
      transport.emit({ type: "command_result", reqId: sentInput.reqId, ok: true, value: { liveViewInput: { editable: false } } });
    }
    expect((await inputPromise).ok).toBe(true);

    unsubCtrl();
    stop();
    client.close();
  });
});
