// discipline-allow: test-bloat-ratio covers File/Diff/Terminal popout dock panelTab encoding and navigated-path handoff
import { afterEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { toastManager } from "../components/ui/toast.tsx";
import type { DesktopThreadPopoutsBridge } from "../env.d.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { decodePanelTab } from "../rightPanel/panelHandoff.ts";
import { encodeSurfacePopoutPanelTab } from "./surfacePopoutClose.ts";
import {
  buildWebSurfacePopoutUrl,
  popOutSurface,
  returnPopoutToMain,
  toDesktopSurfacePopoutRef,
} from "./surfacePopout.ts";

describe("surfacePopout (Desktop + Web launcher and return-to-main)", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("normalizes remote :remote: thread keys into { threadId, machineId } for desktop IPC", async () => {
    const open = vi.fn(async () => ({ ok: true as const, focused: false }));
    const bridge: DesktopThreadPopoutsBridge = {
      open,
      close: vi.fn(async () => ({ closed: true })),
      dock: vi.fn(async () => ({ closed: true })),
      list: vi.fn(async () => []),
    };
    vi.stubGlobal("window", { goat2Desktop: { platform: "darwin", threadPopouts: bridge } });

    const remoteKey = threadKey("thr_remote", { nodeId: "node-studio" });
    const ok = await popOutSurface({
      surface: "file",
      environmentId: "local",
      threadKey: remoteKey,
      targetPath: "README.md",
    });

    expect(ok).toBe(true);
    expect(open).toHaveBeenCalledWith({
      threadId: "thr_remote",
      machineId: "node-studio",
      surface: "file",
      environmentId: "local",
      targetPath: "README.md",
    });
  });

  it("shows localized surface limit and failure toasts on desktop bridge errors", async () => {
    const add = vi.spyOn(toastManager, "add").mockImplementation(() => "toast");
    const bridge: DesktopThreadPopoutsBridge = {
      open: vi.fn(async () => ({ ok: false as const, reason: "limit" as const, limit: 8 })),
      close: vi.fn(async () => ({ closed: true })),
      dock: vi.fn(async () => ({ closed: true })),
      list: vi.fn(async () => []),
    };
    vi.stubGlobal("window", { goat2Desktop: { platform: "win32", threadPopouts: bridge } });

    expect(
      await popOutSurface({ surface: "diff", threadKey: "thr_1", diffScope: "uncommitted" }),
    ).toBe(false);
    expect(add).toHaveBeenLastCalledWith(
      expect.objectContaining({
        title: "Too many popout windows",
        description: expect.stringContaining("8"),
      }),
    );

    bridge.open = vi.fn(async () => {
      throw new Error("IPC error");
    });
    expect(
      await popOutSurface({ surface: "terminal", threadKey: "thr_1", terminalId: "term_1" }),
    ).toBe(false);
    expect(add).toHaveBeenLastCalledWith(
      expect.objectContaining({ type: "error", title: "Could not open popout window" }),
    );
  });

  it("builds same-origin Web URLs forwarding host query and auth token strictly in the #token= hash fragment", () => {
    const ref = toDesktopSurfacePopoutRef({
      surface: "terminal",
      environmentId: "local",
      threadKey: "thr_1",
      terminalId: "term_1",
      cwd: "/repo",
    });
    expect(ref).not.toBeNull();
    const url = buildWebSurfacePopoutUrl(
      ref!,
      { origin: "http://127.0.0.1:5733", search: "?host=ws%3A%2F%2F127.0.0.1%3A4000%2Fws&safeAppearance=1&ignored=1" },
      "secret-tok-123",
    );
    const parsed = new URL(url);
    expect(parsed.origin).toBe("http://127.0.0.1:5733");
    expect(parsed.pathname).toBe("/popout/thread/thr_1");
    expect(parsed.searchParams.get("surface")).toBe("terminal");
    expect(parsed.searchParams.get("terminalId")).toBe("term_1");
    expect(parsed.searchParams.get("host")).toBe("ws://127.0.0.1:4000/ws");
    expect(parsed.searchParams.get("safeAppearance")).toBe("1");
    expect(parsed.searchParams.get("token")).toBeNull();
    expect(parsed.searchParams.get("ignored")).toBeNull();
    expect(parsed.hash).toBe("#token=secret-tok-123");
  });

  it("opens Web popouts without noopener and reports popup-blocked cleanly", async () => {
    const add = vi.spyOn(toastManager, "add").mockImplementation(() => "toast");
    const focus = vi.fn();
    const openSpy = vi.fn(() => ({ focus }));
    vi.stubGlobal("window", {
      location: { origin: "http://127.0.0.1:5733", search: "" },
      open: openSpy,
    });

    const ok = await popOutSurface({ surface: "diff", threadKey: "thr_1" });
    expect(ok).toBe(true);
    expect(openSpy).toHaveBeenCalledTimes(1);
    const [, name, features] = openSpy.mock.calls[0] as unknown as [string, string, string];
    expect(name).toMatch(/^goat2-popout-diff-/u);
    expect(features).toContain("popup=yes");
    expect(features).not.toContain("noopener");
    expect(focus).toHaveBeenCalledTimes(1);

    openSpy.mockReturnValueOnce(null as unknown as { focus: typeof focus });
    const blocked = await popOutSurface({ surface: "diff", threadKey: "thr_1" });
    expect(blocked).toBe(false);
    expect(add).toHaveBeenLastCalledWith(
      expect.objectContaining({ title: "Popout window blocked" }),
    );
  });

  it("returns to main window via Desktop dock or Web opener focus + close", async () => {
    const dock = vi.fn(async () => ({ closed: true }));
    const bridge: DesktopThreadPopoutsBridge = {
      open: vi.fn(async () => ({ ok: true as const, focused: false })),
      close: vi.fn(async () => ({ closed: true })),
      dock,
      list: vi.fn(async () => []),
    };
    vi.stubGlobal("window", { goat2Desktop: { platform: "darwin", threadPopouts: bridge } });
    const ref = toDesktopSurfacePopoutRef({
      surface: "file",
      environmentId: "local",
      threadKey: "thr_1",
      targetPath: "src/a.ts",
    })!;
    await returnPopoutToMain(ref);
    expect(dock).toHaveBeenCalledWith(ref);

    const openerFocus = vi.fn();
    const winClose = vi.fn();
    vi.stubGlobal("window", {
      opener: { closed: false, focus: openerFocus },
      close: winClose,
      location: { assign: vi.fn() },
    });
    await returnPopoutToMain(ref);
    expect(openerFocus).toHaveBeenCalledTimes(1);
    expect(winClose).toHaveBeenCalledTimes(1);
  });

  it("encodes and forwards panelTab when returning File, Diff, and Terminal popouts to main (#10)", async () => {
    const dock = vi.fn(async () => ({ closed: true }));
    const bridge: DesktopThreadPopoutsBridge = {
      open: vi.fn(async () => ({ ok: true as const, focused: false })),
      close: vi.fn(async () => ({ closed: true })),
      dock,
      list: vi.fn(async () => []),
    };
    vi.stubGlobal("window", { goat2Desktop: { platform: "darwin", threadPopouts: bridge } });
    const ref = toDesktopSurfacePopoutRef({
      surface: "file",
      environmentId: "local",
      threadKey: "thr_1",
      targetPath: "src/a.ts",
      line: 42,
    })!;
    const filePanelTab = encodeSurfacePopoutPanelTab(ref, "src/b.ts");
    expect(filePanelTab).toBeDefined();
    await returnPopoutToMain(ref, { panelTab: filePanelTab });
    expect(dock).toHaveBeenCalledWith({ ...ref, panelTab: filePanelTab });

    const threadRef = scopeThreadRef(EnvironmentId.make("local"), ThreadId.make("thr_1"));
    expect(decodePanelTab(threadRef, filePanelTab!)).toMatchObject({
      id: "file:src/b.ts",
      kind: "file",
      relativePath: "src/b.ts",
      revealLine: null,
    });
    const originalFileTab = encodeSurfacePopoutPanelTab(ref, "src/a.ts")!;
    expect(decodePanelTab(threadRef, originalFileTab)).toMatchObject({
      id: "file:src/a.ts",
      kind: "file",
      relativePath: "src/a.ts",
      revealLine: 42,
    });

    const diffRef = toDesktopSurfacePopoutRef({ surface: "diff", threadKey: "thr_1" })!;
    expect(decodePanelTab(threadRef, encodeSurfacePopoutPanelTab(diffRef)!)).toMatchObject({ id: "diff", kind: "diff" });

    const termRef = toDesktopSurfacePopoutRef({ surface: "terminal", threadKey: "thr_1", terminalId: "term_9" })!;
    expect(decodePanelTab(threadRef, encodeSurfacePopoutPanelTab(termRef)!)).toMatchObject({
      id: "terminal:term_9",
      kind: "terminal",
      resourceId: "term_9",
      terminalIds: ["term_9"],
      activeTerminalId: "term_9",
    });
  });
});
