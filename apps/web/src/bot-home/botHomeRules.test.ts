// W5 S5a pure rules: the pinned grid cap and roster order (A3, D3/D4), the Library projection (A2), Suggested (A1) and
// what the Connect Hub reads from Slack and the fleet (UX-STATE-01: unknown stays unknown).
import { describe, expect, it, vi } from "vitest";
import type { ChatAttachment, FleetMachine, LogLine } from "@goat2/contracts-rs";
import { item, line } from "../host/fakeHost.ts";
import type { BotRowData } from "../host/store.ts";
import { suggestions, SUGGESTED_LIMIT } from "../slot-features/bot-inspector/botSuggestions.ts";
import type { HostClient } from "../host/client.ts";
import { computersHubState, SLACK_REFRESH_MS, slackHubState, slackStatusStore } from "./connectStatus.ts";
import { filterLibrary, formatBytes, libraryGroupOf, libraryItems } from "../slot-features/bot-inspector/libraryItems.ts";
import { PINNED_COLUMNS, PINNED_ROWS, pinnedColumns, pinnedTiles, rosterRows } from "./pinnedBots.ts";

const bot = (botId: string, state: BotRowData["state"] = "idle", role: BotRowData["role"] = "member", updatedAt: string | null = null): BotRowData =>
  ({ botId, threadId: null, name: botId, purpose: "", face: null, role, state, line: "", updatedAt, card: null });

describe("pinnedTiles and rosterRows", () => {
  const rows = Array.from({ length: 10 }, (_, i) => bot("b" + i));
  it("caps the grid at two rows of four until expanded, skipping pins whose bot is gone", () => {
    expect(PINNED_COLUMNS * PINNED_ROWS).toBe(8);
    const ids = [...rows.map((r) => r.botId), "deleted"];
    expect(pinnedTiles(rows, ids, false)).toMatchObject({ hidden: 2 });
    expect(pinnedTiles(rows, ids, false).shown.map((r) => r.botId)).toEqual(ids.slice(0, 8));
    expect(pinnedTiles(rows, ids, true)).toMatchObject({ hidden: 0 });
    expect(pinnedTiles(rows, ids, true).shown).toHaveLength(10);
    expect(pinnedTiles(rows, ["b3", "b1"], false).shown.map((r) => r.botId)).toEqual(["b3", "b1"]);
  });
  it("caps a narrower grid at two rows of the columns that fit it (quarter row, at least 52 px a tile)", () => {
    expect([0, 100, 108, 163, 164, 219, 220, 400].map(pinnedColumns)).toEqual([4, 1, 2, 2, 3, 3, 4, 4]);
    const ids = rows.map((r) => r.botId);
    expect(pinnedTiles(rows, ids, false, 2)).toMatchObject({ hidden: 6 });
    expect(pinnedTiles(rows, ids, false, 3).shown).toHaveLength(6);
  });
  it("lists every unpinned bot once: main first, then newest first, whatever each bot is doing", () => {
    const list = [
      bot("z", "idle", "member", "2026-12-16T09:00:00Z"), bot("w", "working", "member", "2026-12-14T09:00:00Z"), bot("m", "idle", "main"),
      bot("n", "needs-you", "member", "2026-12-23T09:00:00Z"), bot("p", "idle", "member", "2026-12-24T14:00:00Z"), bot("a", "idle", "member", "2026-12-24T13:34:00Z"),
    ];
    expect(rosterRows(list, ["p"]).map((r) => r.botId)).toEqual(["m", "a", "n", "z", "w"]);
  });
  it("orders equal times by id and puts bots without a readable time last, whatever order they arrive in", () => {
    // The same moment, written with and without milliseconds and with an offset.
    const list = [bot("x"), bot("c", "idle", "member", "2026-12-24T22:34:00+09:00"), bot("bad", "idle", "member", "soon"), bot("a", "idle", "member", "2026-12-24T13:34:00.000Z"), bot("b", "idle", "member", "2026-12-24T13:34:00Z")];
    expect(rosterRows(list, []).map((r) => r.botId)).toEqual(["a", "b", "c", "bad", "x"]);
    expect(rosterRows([...list].reverse(), []).map((r) => r.botId)).toEqual(["a", "b", "c", "bad", "x"]);
  });
});

const att = (id: string, mimeType: string, type: string = "file"): ChatAttachment => ({ type, id, name: id, mimeType, sizeBytes: 10 });

describe("libraryItems", () => {
  const lines: LogLine[] = [
    line(1, "2026-12-01T00:00:00Z", { type: "input.accepted", inputId: "i1", from: { kind: "user" }, mode: "followup", text: "", clientRequestId: "c1", attachments: [att("a", "image/png", "image")] } as never),
    line(2, "2026-12-01T00:00:01Z", { type: "item.completed", runId: "r", engineLocator: null, item: item("t", "r", "u1", "2026-12-01T00:00:01Z", { type: "user_message", messageId: "m1", text: "", createdBy: { kind: "user" }, creationSource: "composer", inputIntent: "followup", attachments: [att("a", "image/png", "image")] }) } as never),
    line(3, "2026-12-02T00:00:00Z", { type: "item.completed", runId: "r", engineLocator: null, item: item("t", "r", "b1", "2026-12-02T00:00:00Z", { type: "assistant_message", messageId: "m2", text: "", attachments: [att("b", "video/mp4"), att("c", "application/zip")], streaming: false }) } as never),
    line(4, "2026-12-03T00:00:00Z", { type: "input.accepted", inputId: "i2", from: { kind: "child", threadId: "t-child" }, mode: "followup", text: "", clientRequestId: "c2", attachments: [att("d", "text/plain")] } as never),
    line(5, "2026-12-03T00:00:01Z", { type: "run.finished", runId: "r", outcome: "completed" } as never),
  ];
  it("lists each attachment once, newest first, with its sender and media or file kind", () => {
    const items = libraryItems(lines);
    expect(items.map((i) => [i.id, i.kind, i.from, i.at])).toEqual([
      ["d", "file", "other", "2026-12-03T00:00:00Z"],
      ["b", "media", "bot", "2026-12-02T00:00:00Z"],
      ["c", "file", "bot", "2026-12-02T00:00:00Z"],
      ["a", "media", "you", "2026-12-01T00:00:00Z"],
    ]);
    expect(filterLibrary(items, "media", "").map((i) => i.id)).toEqual(["b", "a"]);
    expect(filterLibrary(items, "files", "").map((i) => i.id)).toEqual(["d", "c"]);
    expect(libraryItems([])).toEqual([]);
  });
  it("groups by the local day: today, the six days before, older", () => {
    const now = new Date(2026, 11, 10, 15, 0, 0);
    expect(libraryGroupOf(new Date(2026, 11, 10, 0, 1).toISOString(), now)).toBe("today");
    expect(libraryGroupOf(new Date(2026, 11, 9, 23, 59).toISOString(), now)).toBe("week");
    expect(libraryGroupOf(new Date(2026, 11, 4, 0, 0).toISOString(), now)).toBe("week");
    expect(libraryGroupOf(new Date(2026, 11, 3, 23, 59).toISOString(), now)).toBe("older");
  });
  it("formats sizes", () => {
    expect([formatBytes(512), formatBytes(2048), formatBytes(50 * 1024), formatBytes(3 * 1024 * 1024)]).toEqual(["512 B", "2.0 KB", "50 KB", "3.0 MB"]);
  });
});

describe("suggestions", () => {
  const notSetUp = { kind: "ready", status: "not_set_up" } as const;
  it("offers at most two wired steps, only from known states, never hidden ones", () => {
    expect(SUGGESTED_LIMIT).toBe(2);
    expect(suggestions({ slack: notSetUp, routineCount: 0, hidden: [] })).toEqual(["connect-slack", "create-routine"]);
    expect(suggestions({ slack: notSetUp, routineCount: 0, hidden: ["connect-slack"] })).toEqual(["create-routine"]);
    expect(suggestions({ slack: { kind: "ready", status: "off" }, routineCount: 1, hidden: [] })).toEqual(["connect-slack"]);
    expect(suggestions({ slack: { kind: "ready", status: "connected" }, routineCount: 3, hidden: [] })).toEqual([]);
    // Unknown is not a gap: checking, offline, unsupported Slack and unread routines suggest nothing.
    expect(suggestions({ slack: { kind: "checking" }, routineCount: null, hidden: [] })).toEqual([]);
    expect(suggestions({ slack: { kind: "offline" }, routineCount: null, hidden: [] })).toEqual([]);
    expect(suggestions({ slack: { kind: "unavailable" }, routineCount: null, hidden: [] })).toEqual([]);
    expect(suggestions({ slack: { kind: "error" }, routineCount: null, hidden: [] })).toEqual([]);
  });
});

describe("Connect Hub status", () => {
  const config = { connectionId: "c", enabled: true, hasAppToken: true, hasBotToken: true, hasSigningSecret: true, authMode: "linked", unlinkedRuntimeModeCeiling: "approval-required", channelScope: "all", allowedChannelIds: [], botBindings: [], status: "connected" } as never;
  it("reads Slack: unknown stays unknown, missing tokens is not set up, switched off is off", () => {
    expect(slackHubState(null)).toEqual({ kind: "checking" });
    expect(slackHubState({ kind: "disconnected" })).toEqual({ kind: "offline" });
    expect(slackHubState({ kind: "unavailable" })).toEqual({ kind: "unavailable" });
    expect(slackHubState({ kind: "error", message: "x" })).toEqual({ kind: "error" });
    expect(slackHubState({ kind: "ready", config: null, linkedUsers: [] })).toEqual({ kind: "ready", status: "not_set_up" });
    expect(slackHubState({ kind: "ready", config: { ...(config as object), hasBotToken: false } as never, linkedUsers: [] })).toEqual({ kind: "ready", status: "not_set_up" });
    expect(slackHubState({ kind: "ready", config: { ...(config as object), enabled: false } as never, linkedUsers: [] })).toEqual({ kind: "ready", status: "off" });
    expect(slackHubState({ kind: "ready", config, linkedUsers: [] })).toEqual({ kind: "ready", status: "connected" });
  });
  it("counts online computers only from a live feed", () => {
    const machine = (state: string) => ({ status: { machine: { nodeId: state + Math.random(), name: "m" }, state } }) as unknown as FleetMachine;
    const snapshot = { machines: [machine("online"), machine("offline"), machine("online")] };
    expect(computersHubState({ snapshot, unavailable: null, live: true }, true)).toEqual({ kind: "ready", online: 2, total: 3 });
    expect(computersHubState({ snapshot, unavailable: null, live: false }, true)).toEqual({ kind: "offline" });
    expect(computersHubState({ snapshot: null, unavailable: null, live: false }, false)).toEqual({ kind: "checking" });
    // #4778: a machine switched Off here still arrives as online while Pen sees it; it is not counted online.
    const off = { status: { machine: { nodeId: "off", name: "m" }, state: "online", enabled: false } } as unknown as FleetMachine;
    expect(computersHubState({ snapshot: { machines: [machine("online"), off] }, unavailable: null, live: true }, true)).toEqual({ kind: "ready", online: 1, total: 2 });
    expect(computersHubState({ snapshot: null, unavailable: null, live: true }, true)).toEqual({ kind: "checking" });
    expect(computersHubState({ snapshot, unavailable: "no device id", live: true }, true)).toEqual({ kind: "unavailable" });
  });
});

describe("slackStatusStore", () => {
  it("reads Slack when shown, asks again while shown without flashing Checking, and stops when nothing shows it", async () => {
    vi.useFakeTimers();
    try {
      const listeners = new Set<() => void>();
      const client = { getSnapshot: () => ({ connection: "open", everConnected: true }), subscribe: (l: () => void) => { listeners.add(l); return () => listeners.delete(l); } } as unknown as HostClient;
      const answers = [
        { kind: "ready" as const, config: { connectionId: "c", enabled: true, hasAppToken: true, hasBotToken: true, status: "connecting" } as never, linkedUsers: [] },
        { kind: "ready" as const, config: { connectionId: "c", enabled: true, hasAppToken: true, hasBotToken: true, status: "connected" } as never, linkedUsers: [] },
      ];
      const load = vi.fn(async () => answers[Math.min(load.mock.calls.length - 1, 1)]!);
      const store = slackStatusStore(client, load);
      const seen: string[] = [];
      const stop = store.subscribe(() => { const s = store.get(); seen.push(s.kind === "ready" ? s.status : s.kind); });
      await vi.advanceTimersByTimeAsync(0);
      expect(store.get()).toEqual({ kind: "ready", status: "connecting" });
      await vi.advanceTimersByTimeAsync(SLACK_REFRESH_MS);
      expect(load).toHaveBeenCalledTimes(2);
      expect(store.get()).toEqual({ kind: "ready", status: "connected" });
      expect(seen).toEqual(["checking", "connecting", "connected"]);
      stop();
      await vi.advanceTimersByTimeAsync(SLACK_REFRESH_MS * 3);
      expect(load).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });
});
