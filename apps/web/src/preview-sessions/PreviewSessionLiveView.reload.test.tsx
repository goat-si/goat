// @vitest-environment jsdom
// While a person holds live control of a browser session, Cmd+Shift+R / Ctrl+Shift+R hard-reloads that page through
// live_view_input { type: "reload", ignoreCache: true } and Cmd/Ctrl+R reloads it, as in a local Browser tab. Sent as
// plain keys, the page would get a keydown it cannot act on. A desktop app window keeps receiving the keys.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { ClientFrame, HostFrame, LiveViewInputEvent } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { PreviewSessionPicture } from "./PreviewSessionPicture.tsx";
import type { PreviewCard } from "./PreviewSessionStack.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
HTMLImageElement.prototype.decode = async () => {};

class ScriptedTransport implements Transport {
  state: ConnectionState = "open";
  readonly sent: ClientFrame[] = [];
  private readonly frameCbs = new Set<(frame: HostFrame) => void>();
  send(frame: ClientFrame): void {
    this.sent.push(frame);
  }
  onFrame(cb: (frame: HostFrame) => void): () => void {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }
  onState(): () => void {
    return () => {};
  }
  close(): void {}
  emit(frame: HostFrame): void {
    for (const cb of this.frameCbs) cb(frame);
  }
}

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  vi.restoreAllMocks();
});

async function takeLiveControl(kind: "browser" | "desktop") {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
  const card: PreviewCard = {
    id: `${kind}-live-reload`,
    threadId: "t-live-reload",
    ...(kind === "browser" ? { tabId: "tab-1" } : {}),
    target: kind === "browser" ? "app.example.test" : "Calculator",
    thread: "Live reload",
    status: "working",
    kind,
  };
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
    client.close();
  });
  await act(async () => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null } as HostContextValue}>
        <PreviewSessionPicture card={card} interactiveLiveView />
      </HostProvider>,
    );
  });
  const sub = transport.sent.find((f) => f.type === "subscribe_preview_frames") as
    | Extract<ClientFrame, { type: "subscribe_preview_frames" }>
    | undefined;
  // A desktop subscription leaves surface out (desktop is the default).
  expect(sub?.surface).toBe(kind === "browser" ? "browser" : undefined);
  await act(async () => {
    transport.emit({
      type: "preview_frame",
      subId: sub!.subId,
      threadId: "t-live-reload",
      event: { type: "frame", mime: "image/jpeg", width: 1000, height: 500, data: "AA==", capturedAt: Date.now() } as unknown as Extract<HostFrame, { type: "preview_frame" }>["event"],
    });
  });
  await act(async () => {
    container.querySelector<HTMLButtonElement>("[data-live-view-take-control]")?.click();
    await Promise.resolve();
  });
  const take = transport.sent.find((f) => f.type === "live_view_take_control") as Extract<
    ClientFrame,
    { type: "live_view_take_control" }
  >;
  await act(async () => {
    transport.emit({
      type: "command_result",
      reqId: take.reqId,
      ok: true,
      value: {
        liveViewControl: {
          threadId: "t-live-reload",
          surface: kind,
          ...(kind === "browser" ? { tabId: "tab-1" } : {}),
          controller: "you",
          canOperate: true,
          generation: 1,
          viewportWidth: 1000,
          viewportHeight: 500,
        },
      },
    });
  });
  const surface = container.querySelector<HTMLDivElement>('[data-live-view-interactive="true"]');
  expect(surface).not.toBeNull();
  const inputs = (): LiveViewInputEvent[] =>
    transport.sent.flatMap((f) => (f.type === "live_view_input" ? [f.event] : []));
  const press = (init: KeyboardEventInit): KeyboardEvent => {
    const event = new KeyboardEvent("keydown", { key: "R", code: "KeyR", bubbles: true, cancelable: true, ...init });
    act(() => {
      surface!.dispatchEvent(event);
    });
    return event;
  };
  return { inputs, press };
}

it("hard-reloads a live-controlled browser page on Cmd+Shift+R and reloads it on Cmd+R (macOS)", async () => {
  vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
  const { inputs, press } = await takeLiveControl("browser");
  expect(press({ metaKey: true, shiftKey: true }).defaultPrevented).toBe(true);
  expect(press({ key: "r", metaKey: true }).defaultPrevented).toBe(true);
  // A held chord stays consumed and sends nothing more.
  expect(press({ metaKey: true, shiftKey: true, repeat: true }).defaultPrevented).toBe(true);
  expect(inputs()).toEqual([{ type: "reload", ignoreCache: true }, { type: "reload" }]);
});

it("uses Ctrl+Shift+R off macOS and still sends other keys to the page", async () => {
  vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32");
  const { inputs, press } = await takeLiveControl("browser");
  press({ ctrlKey: true, shiftKey: true });
  press({ key: "a", code: "KeyA" });
  expect(inputs()).toEqual([
    { type: "reload", ignoreCache: true },
    { type: "key", action: "down", key: "a", code: "KeyA", text: "a", modifiers: 0 },
  ]);
});

it("keeps sending Cmd+Shift+R as keys to a live-controlled desktop app window", async () => {
  vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
  const { inputs, press } = await takeLiveControl("desktop");
  press({ metaKey: true, shiftKey: true });
  expect(inputs()).toEqual([expect.objectContaining({ type: "key", action: "down", key: "R", code: "KeyR" })]);
});
