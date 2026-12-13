// @vitest-environment jsdom
// /side on a thread that runs on another machine (owner report 2026-12-05: "/side does nothing" on a mac-studio thread):
// the side chat starts on that machine, next to the thread (GOAT 1 SideChatSurface.tsx:92-105 creates it in the parent's
// environment), its tab opens here under the thread's machine-scoped key, and the question goes to the side chat there.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { demoWorld } from "../host/demoWorld.ts";
import { memoryStorage } from "../host/outbox.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel.tsx";
import { liveSideChats, useSideChats } from "./sideChatPort";
import { useSideChatStarts } from "./sideChatStarts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

class ScriptedTransport {
  state = "open" as const;
  sent: Array<Record<string, unknown>> = [];
  private cbs = new Set<(frame: unknown) => void>();
  send(frame: unknown) { this.sent.push(frame as Record<string, unknown>); }
  onFrame(cb: (frame: unknown) => void) { this.cbs.add(cb); return () => { this.cbs.delete(cb); }; }
  onState() { return () => {}; }
  emit(frame: unknown) { for (const cb of this.cbs) cb(frame); }
  close() {}
}

const MACHINE = { nodeId: "studio-node", name: "mac-studio" };
const base = demoWorld().threads["t-copy"]!.card;
const remoteCard = (id: string, patch: Partial<ThreadCard> = {}): ThreadCard =>
  ({ ...base, id, title: id, archivedAt: null, sideChatOf: null, parent: null, machine: MACHINE, ...patch }) as ThreadCard;

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  useRightPanelStore.setState({ byThreadKey: {} });
  useSideChatStarts.setState({ byParent: {} });
});

async function mount(flags: Record<string, boolean>) {
  const transport = new ScriptedTransport();
  const client = new HostClient(transport as never, { outbox: memoryStorage(), cache: null, demo: null });
  const parentKey = threadKey("remote-1", MACHINE);
  let chats: ReturnType<typeof useSideChats> | null = null;
  function Probe() {
    chats = useSideChats(parentKey, client.getSnapshot().state.cards);
    return createElement("div", { "data-notice": chats.notice ?? "" });
  }
  client.watchHostStatus(() => {});
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(createElement(HostProvider, { value: { client, desktop: false, build: null, now: () => new Date("2026-12-05T07:00:00Z") }, children: createElement(Probe) })));
  const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards");
  const statusSub = transport.sent.find((f) => f.type === "subscribe_host_status");
  act(() => {
    transport.emit({ type: "card_changed", subId: cardsSub!.subId, card: remoteCard("remote-1", { title: "Thread on mac-studio" }) });
    transport.emit({ type: "cards_caught_up", subId: cardsSub!.subId, cursor: { epoch: "e1", cardSeq: 1 } });
    transport.emit({ type: "host_status", subId: statusSub!.subId, ...flags });
  });
  cleanup = () => { act(() => root.unmount()); host.remove(); client.close(); };
  return { transport, client, parentKey, host, chats: () => chats! };
}

it("/side <question> on a remote thread starts Side 1 on its machine, opens its tab and asks there", async () => {
  const { transport, parentKey, chats } = await mount({ remoteThreadCommands: true, remoteSideChatFork: true });
  act(() => { chats().newSideChat({ prompt: "what changed?" }); });
  const start = transport.sent.find((f) => f.type === "create_side_chat") as Record<string, unknown> & { reqId: string };
  // Sent to the thread's machine: the parent by its own id there, and the machine.
  expect(start).toMatchObject({ type: "create_side_chat", title: "Side 1", threadId: "remote-1", machine: { nodeId: "studio-node" } });
  await act(async () => {
    transport.emit({ type: "command_result", reqId: start.reqId, ok: true, value: { threadId: "side-9" } });
    await Promise.resolve();
    await Promise.resolve();
  });
  const sideKey = threadKey("side-9", MACHINE);
  // The tab the person sees: Side 1, in the remote thread's panel.
  const surfaces = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, rightPanelThreadRef(parentKey)).surfaces;
  expect(surfaces.filter((s) => s.kind === "side-chat").map((s) => ({ title: (s as { title: string }).title, threadId: "threadId" in s ? s.threadId : null })))
    .toEqual([{ title: "Side 1", threadId: sideKey }]);
  // The machine's side chat card arrives (relayed cards): the question goes to it, on that machine.
  const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards");
  await act(async () => {
    transport.emit({ type: "card_changed", subId: cardsSub!.subId, card: remoteCard("side-9", { title: "Side 1", sideChatOf: "remote-1" }) });
    await Promise.resolve();
  });
  // Cards publish on the next frame: the question goes out once the side chat's card is there.
  await vi.waitFor(() => expect(transport.sent.some((f) => f.type === "send_input")).toBe(true));
  const ask = transport.sent.find((f) => f.type === "send_input") as Record<string, unknown> | undefined;
  expect(ask).toMatchObject({ threadId: "side-9", text: "what changed?", machine: { nodeId: "studio-node" } });
});

it("an older host says to update it instead of doing nothing", async () => {
  const { transport, host, chats } = await mount({ remoteThreadCommands: true });
  await act(async () => { chats().newSideChat({ prompt: "x" }); await Promise.resolve(); await Promise.resolve(); });
  expect(transport.sent.some((f) => f.type === "create_side_chat" || f.type === "start_thread")).toBe(false);
  expect(host.querySelector("[data-notice]")!.getAttribute("data-notice")).toBe("Update GOAT 2 on this machine to open side chats on mac-studio.");
});

it("a local thread never takes a remote side chat whose parent has the same raw id, and a remote side chat with an unsent message is archived, never deleted", async () => {
  const { transport, client, parentKey, chats } = await mount({ remoteThreadCommands: true, remoteSideChatFork: true, remoteDeleteArchive: true });
  const cardsSub = transport.sent.find((f) => f.type === "subscribe_cards");
  // This Mac has its own "remote-1" (ids are per machine) with no side chats.
  const { machine: _m, ...local } = remoteCard("remote-1", { title: "Local twin" });
  await act(async () => {
    transport.emit({ type: "card_changed", subId: cardsSub!.subId, card: local });
    transport.emit({ type: "card_changed", subId: cardsSub!.subId, card: remoteCard("side-9", { title: "Side 1", sideChatOf: "remote-1" }) });
    await Promise.resolve();
  });
  await vi.waitFor(() => expect(client.getSnapshot().state.cards["remote-1"]).toBeDefined());
  const cards = client.getSnapshot().state.cards;
  expect(liveSideChats(cards, "remote-1").map((s) => s.id)).toEqual([]);
  const sideKey = threadKey("side-9", MACHINE);
  expect(liveSideChats(cards, parentKey).map((s) => s.id)).toEqual([sideKey]);
  // A message to the remote side chat is still in the outbox (not sent yet): closing its tab archives it there.
  client.sendMessage({ threadId: "side-9", machine: MACHINE }, "pending", "followup");
  transport.sent.length = 0;
  act(() => { chats().closeSideChats([sideKey]); });
  expect(transport.sent.some((f) => f.type === "delete_thread")).toBe(false);
  expect(transport.sent.find((f) => f.type === "archive_thread")).toMatchObject({ threadId: "side-9", archived: true, machine: { nodeId: "studio-node" } });
});
