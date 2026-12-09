// P4-C frame 1 (Part 4): opening a thread before the host's cards arrive (a cold start without a cache, the hosted web,
// a cards_reset) showed only an "Updating" line and no composer, so what the person typed went nowhere and the composer
// popped in under them when the card landed. Chromium, the app's styles and the real ThreadMode: the opening thread
// shows its own composer at once; text typed before and after the card arrives lands in that one editor, which keeps
// the focus and its place on screen, and nothing is sent (nor a new thread started) before the card is there.
import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import "../../../app.css";
import "../../index.css";
import "../v1-entry.css";
import { HostClient } from "../../../host/client.ts";
import { HostProvider } from "../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../../host/transport.ts";
import type { ClientFrame, HostFrame, ThreadCard } from "../../../host/wire.ts";
import { ProvidersProvider } from "../../../providers/context.tsx";
import { ThreadMode } from "../../../threads/ThreadMode.tsx";
import { DEFAULT_UI, type UiState } from "../../../ui-state/uiState.ts";

vi.setConfig({ testTimeout: 60_000 });

const THREAD = "t-opening";
const AT = "2026-12-10T09:00:00.000Z";

class TestTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frameCbs = new Set<(f: HostFrame) => void>();
  send(frame: ClientFrame) { this.sent.push(frame); }
  onFrame(cb: (f: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
  onState() { return () => {}; }
  emit(frame: HostFrame) { act(() => { for (const cb of this.frameCbs) cb(frame); }); }
  close() {}
}

const card = (): ThreadCard => ({
  id: THREAD, kind: "user", title: "Opening before the cards", projectId: null, botId: null, parent: null,
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-5" }, runtimeMode: "full-access", cwd: "/repo" },
  engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "", children: { running: 0, total: 0 },
  followUpMode: "steer", archivedAt: null, updatedAt: AT, epoch: "e1", appliedSeq: 0, cardSeq: 1,
}) as ThreadCard;

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
});

const editor = () => document.querySelector<HTMLElement>('[data-chat-composer-area] [data-testid="composer-editor"]');
const composerBox = () => document.querySelector<HTMLElement>("[data-chat-composer-area] [data-goat2-composer]")!.getBoundingClientRect();
const writes = (transport: TestTransport) => transport.sent.filter((f) => f.type === "start_thread" || f.type === "send_input").length;
const frame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));

it("an opening thread takes typing in its own composer before its card arrives and keeps it, focused and in place, after", async () => {
  await page.viewport(1280, 800);
  const transport = new TestTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  const host = document.createElement("div");
  host.style.cssText = "height:800px;width:1280px;display:flex;flex-direction:column;";
  document.body.append(host);
  const root = createRoot(host);
  cleanups.push(() => { act(() => root.unmount()); client.close(); host.remove(); });
  function App() {
    const [ui, update] = useState<UiState>({ ...DEFAULT_UI, mode: "threads", threadId: THREAD, sidebarOpen: false });
    return (
      <HostProvider value={{ client, desktop: false, build: null, now: () => new Date(AT) }}>
        <ProvidersProvider port={null}>
          <ThreadMode ui={ui} setUi={(patch) => update((prev) => ({ ...prev, ...(typeof patch === "function" ? patch(prev) : patch) }))} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} />
        </ProvidersProvider>
      </HostProvider>
    );
  }
  act(() => root.render(<App />));

  // Frame 1: the cards have not arrived. The pane says the thread is opening, and the thread's composer is there.
  await vi.waitFor(() => expect(document.querySelector("[data-thread-opening]")?.textContent).toBe("Updating"));
  expect(document.querySelector("[data-new-thread-hero]")).toBeNull();
  const opened = editor();
  expect(opened).not.toBeNull();
  await userEvent.click(opened!);
  await userEvent.keyboard("abc");
  expect(opened!.textContent).toBe("abc");
  // Enter before the card: nothing goes out (no send, no new thread) and the text stays.
  await userEvent.keyboard("{Enter}");
  expect(writes(transport)).toBe(0);
  expect(opened!.textContent).toBe("abc");
  const before = composerBox();

  // The card arrives and the cards catch up: the same editor, still focused, still where it was.
  const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards");
  if (!cardsSub || cardsSub.type !== "subscribe_cards") throw new Error("no cards subscription");
  transport.emit({ type: "card_changed", subId: cardsSub.subId, card: card() });
  transport.emit({ type: "cards_caught_up", subId: cardsSub.subId, cursor: { epoch: "e1", cardSeq: 1 } });
  await vi.waitFor(() => expect(document.querySelector("[data-thread-opening]")).toBeNull());
  expect(editor()).toBe(opened);
  expect(opened!.isConnected).toBe(true);
  expect(opened!.contains(document.activeElement)).toBe(true);
  const after = composerBox();
  expect({ top: after.top, left: after.left, width: after.width, height: after.height }).toEqual({ top: before.top, left: before.left, width: before.width, height: before.height });

  // Typing goes on in the same draft without a dropped key.
  await userEvent.keyboard("def");
  expect(opened!.textContent).toBe("abcdef");
  expect(writes(transport)).toBe(0);

  // The thread's view catches up and its details card (open inline by default) measures itself: the composer still has
  // not moved, and the editor is still the one the person typed in.
  await vi.waitFor(() => expect(transport.sent.some((f) => f.type === "subscribe_thread")).toBe(true));
  const sub = (transport.sent.find((f) => f.type === "subscribe_thread") as Extract<ClientFrame, { type: "subscribe_thread" }>).subId;
  transport.emit({ type: "thread_caught_up", subId: sub, threadId: THREAD, cursor: { epoch: "e1", seq: 0 } } as HostFrame);
  await vi.waitFor(() => expect(document.querySelector("[data-started-thread-canvas] [data-thread-details-panel='inline']")).not.toBeNull());
  for (let i = 0; i < 3; i++) await frame();
  const settled = composerBox();
  expect({ top: settled.top, left: settled.left, width: settled.width, height: settled.height }).toEqual({ top: before.top, left: before.left, width: before.width, height: before.height });
  expect(editor()).toBe(opened);
});
