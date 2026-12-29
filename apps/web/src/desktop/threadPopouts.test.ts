import { afterEach, describe, expect, it, vi } from "vitest";
import type { ContextMenuItem } from "@goat2/contracts";
import { toastManager } from "../components/ui/toast.tsx";
import type { DesktopThreadPopoutsBridge } from "../env.d.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { parseThreadPopoutLocation } from "../popout/threadPopoutLocation.ts";
import type { Goat2SidebarCard } from "../sidebar/cardShell.ts";
import { runThreadMenuPick, threadMenuItems, type ThreadMenuActions } from "../sidebar/threadMenu.ts";
import { isPopoutCloseShortcut } from "../popout/SurfacePopoutViews.tsx";
import { popOutThread, threadPopoutRefOfKey } from "./threadPopouts.ts";

const NOW = new Date("2026-12-12T09:00:00Z");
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
  updatedAt: "2026-12-12T08:00:00Z",
  ...over,
});
const ids = (items: ReadonlyArray<ContextMenuItem<string>>) => items.map((item) => item.id);

function stubBridge(open: DesktopThreadPopoutsBridge["open"]) {
  const bridge: DesktopThreadPopoutsBridge = {
    open: vi.fn(open),
    close: vi.fn(async () => ({ closed: true })),
    dock: vi.fn(async () => ({ closed: true })),
    list: vi.fn(async () => []),
  };
  vi.stubGlobal("window", { goat2Desktop: { platform: "darwin", threadPopouts: bridge } });
  return bridge;
}

describe("Pop out thread (desktop thread popouts)", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("is offered only in the desktop app, beside Fork in the thread menu and the command palette", () => {
    expect(ids(threadMenuItems(card(), NOW).items)).not.toContain("pop-out");
    stubBridge(async () => ({ ok: true, focused: false }));
    const items = threadMenuItems(card(), NOW).items;
    const at = ids(items).indexOf("pop-out");
    expect(at).toBeGreaterThan(ids(items).indexOf("find"));
    expect(items[at]).toMatchObject({ label: "Pop out thread", icon: "external-link" });
    expect(items[at]?.disabled ?? false).toBe(false);
    // A remote thread pops out too: its window shows it through this host.
    const remote = card({ machine: { nodeId: "node-b", name: "Studio" } } as Partial<Goat2SidebarCard>);
    expect(threadMenuItems(remote, NOW).items.find((item) => String(item.id) === "pop-out")?.disabled ?? false).toBe(false);
  });

  it("opens the picked thread's window with its machine", async () => {
    const bridge = stubBridge(async () => ({ ok: true, focused: false }));
    const remote = card({ machine: { nodeId: "node-b", name: "Studio" } } as Partial<Goat2SidebarCard>);
    runThreadMenuPick("pop-out", remote, [], NOW, {} as ThreadMenuActions);
    runThreadMenuPick("pop-out", card(), [], NOW, {} as ThreadMenuActions);
    await Promise.resolve();
    expect(bridge.open).toHaveBeenNthCalledWith(1, { threadId: "thr_1", machineId: "node-b" });
    expect(bridge.open).toHaveBeenNthCalledWith(2, { threadId: "thr_1", machineId: null });
  });

  it("says why no window opened: the popout limit, or a window the app could not make", async () => {
    const add = vi.spyOn(toastManager, "add").mockImplementation(() => "toast");
    stubBridge(async () => ({ ok: false, reason: "limit", limit: 8 }));
    await popOutThread({ threadId: "t", machineId: null });
    expect(add).toHaveBeenLastCalledWith(expect.objectContaining({ title: "Too many popped-out threads", description: expect.stringContaining("8") }));
    stubBridge(async () => {
      throw new Error("Untrusted IPC sender.");
    });
    await popOutThread({ threadId: "t", machineId: null });
    expect(add).toHaveBeenLastCalledWith(expect.objectContaining({ type: "error", title: "Could not pop out the thread" }));
    add.mockClear();
    stubBridge(async () => ({ ok: true, focused: true }));
    await popOutThread({ threadId: "t", machineId: null });
    expect(add).not.toHaveBeenCalled();
  });

  it("reads the popped-out thread from the popout's address and a cards key back to its machine", () => {
    expect(parseThreadPopoutLocation("/popout/thread/t%3A1", "")).toEqual({ threadId: "t:1", machineId: null });
    expect(parseThreadPopoutLocation("/popout/thread/t-1", "?machine=node-b")).toEqual({ threadId: "t-1", machineId: "node-b" });
    for (const [path, search] of [["/", ""], ["/popout/thread/", ""], ["/popout/thread/a/b", ""], ["/popout/thread/..", ""], ["/popout/thread/%E0%A4%A", ""], ["/popout/thread/a%20b", ""]]) {
      expect(parseThreadPopoutLocation(path as string, search as string), path).toBeNull();
    }
    expect(parseThreadPopoutLocation("/popout/thread/t", "?machine=bad%20id")).toEqual({ threadId: "t", machineId: null });
    expect(threadPopoutRefOfKey(threadKey("t-2", { nodeId: "node-b" }))).toEqual({ threadId: "t-2", machineId: "node-b" });
    // A raw id is this machine's thread, also when it is opened from a remote thread's popout.
    expect(threadPopoutRefOfKey("t-3")).toEqual({ threadId: "t-3", machineId: null });
  });

  it("matches Cmd+W on macOS and Ctrl+W on non-macOS while preserving Ctrl+W in non-macOS terminal popouts (#10)", () => {
    const cmdW = { key: "w", code: "KeyW", metaKey: true, ctrlKey: false, altKey: false, shiftKey: false };
    const ctrlW = { key: "w", code: "KeyW", metaKey: false, ctrlKey: true, altKey: false, shiftKey: false };
    expect(isPopoutCloseShortcut(cmdW, { platform: "darwin", surface: "file" })).toBe(true);
    expect(isPopoutCloseShortcut(cmdW, { platform: "darwin", surface: "terminal" })).toBe(true);
    expect(isPopoutCloseShortcut(ctrlW, { platform: "darwin", surface: "terminal" })).toBe(false);
    expect(isPopoutCloseShortcut(ctrlW, { platform: "linux", surface: "file" })).toBe(true);
    expect(isPopoutCloseShortcut(ctrlW, { platform: "linux", surface: "diff" })).toBe(true);
    expect(isPopoutCloseShortcut(ctrlW, { platform: "linux", surface: "terminal" })).toBe(false);
    expect(isPopoutCloseShortcut({ ...cmdW, isComposing: true }, { platform: "darwin", surface: "file" })).toBe(false);
    expect(isPopoutCloseShortcut({ ...cmdW, repeat: true }, { platform: "darwin", surface: "file" })).toBe(false);
    // AZERTY Undo (Cmd/Ctrl+Z on physical KeyW) must NOT close the popout; Korean ㅈ on KeyW MUST close it.
    expect(isPopoutCloseShortcut({ ...cmdW, key: "z", code: "KeyW" }, { platform: "darwin", surface: "file" })).toBe(false);
    expect(isPopoutCloseShortcut({ ...ctrlW, key: "z", code: "KeyW" }, { platform: "linux", surface: "file" })).toBe(false);
    expect(isPopoutCloseShortcut({ ...cmdW, key: "ㅈ", code: "KeyW" }, { platform: "darwin", surface: "file" })).toBe(true);
    expect(isPopoutCloseShortcut({ ...ctrlW, key: "ㅈ", code: "KeyW" }, { platform: "linux", surface: "file" })).toBe(true);
  });
});
