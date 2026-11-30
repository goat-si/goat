import { describe, expect, it } from "vitest";
import type { ContextMenuItem } from "@goat/contracts";
import { resolveSnoozePresets } from "@goat/client-runtime/state/thread-settled";
import type { Goat2SidebarCard } from "./cardShell.ts";
import { LATER_UPDATE, runThreadMenuPick, threadLinkMarkdown, threadMenuItems, type ThreadMenuActions } from "./threadMenu.ts";

const NOW = new Date("2026-11-30T09:00:00Z");
const card = (over: Partial<Goat2SidebarCard> = {}): Goat2SidebarCard => ({
  id: "thr_1",
  kind: "user",
  title: "Fix the build",
  projectId: null,
  parent: null,
  engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "m" }, runtimeMode: "full-access", cwd: "/w/app" },
  status: "idle",
  needsYou: null,
  latestAnswerExcerpt: "",
  archivedAt: null,
  updatedAt: "2026-11-30T08:00:00Z",
  ...over,
});
const flat = (items: ReadonlyArray<ContextMenuItem<string>>): ContextMenuItem<string>[] =>
  items.flatMap((item) => [item, ...flat(item.children ?? [])]);
const byId = (items: ReadonlyArray<ContextMenuItem<string>>, id: string) => flat(items).find((item) => item.id === id);
/** A live item: present and not disabled (absent fails, unlike a bare not.toBe(true)). */
const live = (items: ReadonlyArray<ContextMenuItem<string>>, id: string) => {
  const item = byId(items, id);
  expect(item, id).toBeDefined();
  expect(item?.disabled ?? false, id).toBe(false);
};

describe("sidebar thread menu (v1 buildThreadActionMenuItems over a host card)", () => {
  it("offers v1's thread actions in v1's order, the host-backed ones live", () => {
    const { items } = threadMenuItems(card(), NOW);
    expect(items.map((item) => item.id)).toEqual([
      "find",
      "pin",
      "settle",
      "snooze",
      "rename",
      "regenerate-title",
      "mark-unread",
      "auto-settle",
      "copy",
      "project-settings",
      "archive",
      "delete",
    ]);
    for (const id of ["find", "pin", "settle", "snooze", "rename", "regenerate-title", "auto-settle", "copy", "archive", "delete"]) live(items, id);
    expect(flat(byId(items, "copy")?.children ?? []).map((item) => item.id)).toEqual(["copy-path", "copy-thread", "copy-thread-id"]);
  });

  it("shows actions without a host command disabled with the later-update note, never hidden", () => {
    const { items } = threadMenuItems(card(), NOW);
    for (const id of ["mark-unread", "project-settings"]) {
      const item = byId(items, id);
      expect(item, id).toBeDefined();
      expect(item?.disabled, id).toBe(true);
      expect(item?.detail, id).toBe(LATER_UPDATE);
    }
    // The snooze presets are v1's, in v1's order, and live; Custom… (v1's dialog, P5-U) comes last and is live too.
    const children = byId(items, "snooze")?.children ?? [];
    expect(children.map((item) => item.id)).toEqual([...resolveSnoozePresets(NOW).map((p) => "snooze:" + p.id), "snooze:custom"]);
    for (const preset of children) live(items, preset.id);
  });

  it("a search result cannot rename (v1 canRename: !fromSearch); the list row can", () => {
    expect(byId(threadMenuItems(card(), NOW, { fromSearch: true }).items, "rename")?.disabled).toBe(true);
    live(threadMenuItems(card(), NOW).items, "rename");
  });

  it("disables a snooze the host refuses: an open approval or a queued run (v1 canSnooze)", () => {
    for (const over of [{ needsYou: { kind: "approval", summary: "Run tests?" } }, { status: "queued" }]) {
      expect(byId(threadMenuItems(card(over), NOW).items, "snooze")?.disabled, JSON.stringify(over)).toBe(true);
    }
    // A question can be snoozed ("ask me later"), and so can a running thread.
    live(threadMenuItems(card({ needsYou: { kind: "question", summary: "Which file?" } }), NOW).items, "snooze");
    live(threadMenuItems(card({ status: "running" }), NOW).items, "snooze");
  });

  it("an automatically settled card (the host writes settledOverride settled) offers Un-settle", () => {
    const { items } = threadMenuItems(card({ settledOverride: "settled" }), NOW);
    live(items, "unsettle");
    expect(byId(items, "settle")).toBeUndefined();
    live(threadMenuItems(card({ settledOverride: "active" }), NOW).items, "settle");
  });

  it("follows the card: pinned, settled, snoozed, auto-settle off, running", () => {
    const { items } = threadMenuItems(
      card({
        pinnedAt: "2026-11-30T07:00:00Z",
        settledOverride: "settled",
        snoozedUntil: "2026-11-30T10:00:00Z",
        autoSettleDisabledAt: "2026-11-30T06:00:00Z",
        status: "running",
      }),
      NOW,
    );
    expect(byId(items, "unpin")?.label).toBe("Unpin thread");
    expect(byId(items, "unsettle")?.label).toBe("Un-settle thread");
    expect(byId(items, "unsnooze")?.label).toBe("Wake thread");
    expect(byId(items, "auto-settle:disabled")?.checked).toBe(true);
    // v1 disables archive while a run is going.
    expect(byId(items, "archive")?.disabled).toBe(true);
    // A snooze that has run out reads as awake.
    expect(byId(threadMenuItems(card({ snoozedUntil: "2026-11-30T08:59:00Z" }), NOW).items, "snooze")).toBeDefined();
  });

  it("copies a thread as a GOAT thread link", () => {
    expect(threadLinkMarkdown(card())).toBe("[Fix the build](goat-thread://v1/thr_1)");
  });

  it("runs each pick as its host command with the card's values", () => {
    const calls: unknown[][] = [];
    const rec = (name: string) => (...args: unknown[]) => { calls.push([name, ...args]); };
    const actions: ThreadMenuActions = {
      pin: rec("pin"), unpin: rec("unpin"), settle: rec("settle"), unsettle: rec("unsettle"), snooze: rec("snooze"), customSnooze: rec("customSnooze"),
      unsnooze: rec("unsnooze"), setAutoSettle: rec("setAutoSettle"), rename: rec("rename"), regenerateTitle: rec("regenerateTitle"),
      archive: rec("archive"), delete: rec("delete"), copy: rec("copy"),
    };
    const presets = resolveSnoozePresets(NOW);
    for (const id of ["pin", "unpin", "settle", "unsettle", "unsnooze", "auto-settle:enabled", "auto-settle:disabled", "rename", "regenerate-title", "archive", "copy-path", "copy-thread", "copy-thread-id", "delete", "mark-unread"]) {
      runThreadMenuPick(id, card(), presets, NOW, actions);
    }
    runThreadMenuPick("snooze:" + presets[0]!.id, card(), presets, NOW, actions);
    runThreadMenuPick("snooze:custom", card(), presets, NOW, actions);
    expect(calls).toEqual([
      ["pin"], ["unpin"], ["settle"], ["unsettle"], ["unsnooze"], ["setAutoSettle", true], ["setAutoSettle", false], ["rename"], ["regenerateTitle"], ["archive"],
      ["copy", "/w/app", "path"], ["copy", "[Fix the build](goat-thread://v1/thr_1)", "thread link"], ["copy", "thr_1", "thread ID"], ["delete"],
      ["snooze", presets[0]!.snoozedUntil], ["customSnooze"],
    ]);
  });

  it("shows a title regeneration in progress as v1's disabled \"Regenerating…\"", () => {
    const item = byId(threadMenuItems(card({ titleRegeneration: { requestId: "r1" } }), NOW).items, "regenerate-title");
    expect(item?.label).toBe("Regenerating…");
    expect(item?.disabled).toBe(true);
    expect(byId(threadMenuItems(card(), NOW).items, "regenerate-title")?.label).toBe("Regenerate title");
  });
});
