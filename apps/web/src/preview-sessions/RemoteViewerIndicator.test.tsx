// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import type { ClientFrame, HostFrame, LiveViewRemoteState } from "@goat2/contracts-rs";
import { HostClient } from "../host/client";
import type { ConnectionState, Transport } from "../host/transport";
import { memoryStorage } from "../host/outbox";
import { HostProvider } from "../host/HostProvider";
import { V1I18n } from "../i18n";
import { RemoteViewerIndicator } from "./RemoteViewerIndicator";

beforeAll(() => RemoteViewerIndicator.preload());

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
if (typeof Element !== "undefined" && typeof Element.prototype.getAnimations !== "function") {
  Element.prototype.getAnimations = () => [];
}
if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class ResizeObserver {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}

class ScriptedTransport implements Transport {
  private readonly handler: (frame: ClientFrame, emit: (frame: HostFrame) => void) => void;
  state: ConnectionState = "closed";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(frame: HostFrame) => void>();
  private stateCbs = new Set<(state: ConnectionState) => void>();
  constructor(handler: (frame: ClientFrame, emit: (frame: HostFrame) => void) => void) {
    this.handler = handler;
  }
  send(frame: ClientFrame) {
    this.sent.push(frame);
    this.handler(frame, (reply) => this.emit(reply));
  }
  onFrame(cb: (frame: HostFrame) => void) {
    this.frameCbs.add(cb);
    return () => void this.frameCbs.delete(cb);
  }
  onState(cb: (state: ConnectionState) => void) {
    this.stateCbs.add(cb);
    return () => void this.stateCbs.delete(cb);
  }
  open() {
    this.state = "open";
    for (const cb of this.stateCbs) cb("open");
  }
  emit(frame: HostFrame) {
    for (const cb of this.frameCbs) cb(frame);
  }
  close() {
    this.state = "closed";
    for (const cb of this.stateCbs) cb("closed");
  }
}

const NONE: LiveViewRemoteState = { sessions: [], paused: false };
const PHONE: LiveViewRemoteState = {
  sessions: [{ threadId: "t-1", surface: "browser", tabId: "tab-2", viewer: "phone" }],
  paused: false,
};

let root: Root | null = null;
let container: HTMLDivElement | null = null;
afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
});

function mount(answer: (action: string) => LiveViewRemoteState) {
  const transport = new ScriptedTransport((frame, emit) => {
    if (frame.type === "live_view_remote_guard") {
      queueMicrotask(() =>
        emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { liveViewRemote: answer(frame.action) } } as HostFrame),
      );
    }
  });
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
  transport.open();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  act(() => {
    root!.render(
      <V1I18n>
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <RemoteViewerIndicator />
        </HostProvider>
      </V1I18n>,
    );
  });
  return transport;
}

const pill = () => document.querySelector<HTMLElement>("[data-remote-viewer-indicator]");
const guardActions = (transport: ScriptedTransport) =>
  transport.sent.flatMap((frame) => (frame.type === "live_view_remote_guard" ? [frame.action] : []));

describe("RemoteViewerIndicator", () => {
  it("reads the state on connect and stays hidden with no remote viewer", async () => {
    const transport = mount(() => NONE);
    await act(async () => {});
    expect(guardActions(transport)).toEqual(["status"]);
    expect(pill()).toBeNull();
  });

  it("shows while a phone controls a tab, pauses and resumes, and disappears after Cut", async () => {
    let state = PHONE;
    const transport = mount((action) => {
      if (action === "pause") state = { ...state, paused: true };
      if (action === "resume") state = { ...state, paused: false };
      if (action === "cut") state = NONE;
      return state;
    });
    await act(async () => {});
    expect(pill()?.textContent).toContain("Remote viewer active");
    expect(pill()?.textContent).toContain("Paired phone");
    expect(pill()?.getAttribute("role")).toBe("status");

    await act(async () => document.querySelector<HTMLButtonElement>("[data-remote-viewer-pause]")!.click());
    expect(guardActions(transport).at(-1)).toBe("pause");
    expect(pill()?.textContent).toContain("Remote control paused");
    expect(pill()?.hasAttribute("data-paused")).toBe(true);

    await act(async () => document.querySelector<HTMLButtonElement>("[data-remote-viewer-pause]")!.click());
    expect(guardActions(transport).at(-1)).toBe("resume");
    expect(pill()?.textContent).toContain("Remote viewer active");

    await act(async () => document.querySelector<HTMLButtonElement>("[data-remote-viewer-cut]")!.click());
    expect(guardActions(transport).at(-1)).toBe("cut");
    expect(pill()).toBeNull();
  });

  it("appears when the host pushes a new remote session", async () => {
    const transport = mount(() => NONE);
    await act(async () => {});
    expect(pill()).toBeNull();
    act(() => transport.emit({ type: "live_view_remote_changed", state: PHONE } as HostFrame));
    expect(pill()?.textContent).toContain("1 browser tab");
  });
});
