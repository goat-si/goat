import { describe, expect, it, vi } from "vitest";
import type { ClientFrame, MachineRef } from "@goat2/contracts-rs";
import {
  attachWatch,
  createPreviewFrameWatch,
  createPullRequestWatch,
  createVcsBranchWatch,
  createVcsStatusWatch,
  keybindingsSaveBody,
  listDesktopAppsBody,
  liveViewControlBody,
  liveViewControlOf,
  liveViewInputFrame,
  liveViewNavigateBody,
  notifyListeners,
  previewFramesSubscribeFrame,
  pullRequestSubscribeFrame,
  remotePanelAllows,
  stopComputerUseBody,
  subscribePanelWatch,
  vcsBranchSubscribeFrame,
  vcsStatusSubscribeFrame,
  type PanelGate,
  type WatchLifecyclePort,
  type WatchRegistry,
} from "./watchCommands.ts";
import type { CommandResult } from "./wire.ts";

const machine: MachineRef = { nodeId: "node-b", name: "Studio" };

function fakePort(open = true): WatchLifecyclePort & { sent: ClientFrame[]; open: boolean } {
  let counter = 0;
  const port = {
    sent: [] as ClientFrame[],
    open,
    isOpen: () => port.open,
    send: (frame: ClientFrame) => { port.sent.push(frame); },
    nextSubId: (prefix: string) => prefix + "-" + ++counter,
  };
  return port;
}

const gate = (over: Partial<PanelGate> = {}): PanelGate => ({
  remotePanels: true,
  remotePanelsSupported: true,
  outdatedError: (m) => ({ reason: "remote_outdated", message: "old host for " + m.name }),
  ...over,
});

describe("watch lifecycle", () => {
  it("subscribes on attach while open and unsubscribes on release", () => {
    const port = fakePort();
    const registry: WatchRegistry<{ subId: string | null }> = { watches: new Set(), subs: new Map() };
    const watch = { subId: null as string | null };
    const release = attachWatch(registry, watch, port, (w) => {
      w.subId = port.nextSubId("x");
      registry.subs.set(w.subId, w);
    });
    expect(registry.watches.has(watch)).toBe(true);
    expect(watch.subId).toBe("x-1");
    release();
    expect(registry.watches.size).toBe(0);
    expect(registry.subs.size).toBe(0);
    expect(watch.subId).toBeNull();
    expect(port.sent).toEqual([{ type: "unsubscribe", subId: "x-1" }]);
  });

  it("only registers while closed and sends nothing on release", () => {
    const port = fakePort(false);
    const registry: WatchRegistry<{ subId: string | null }> = { watches: new Set(), subs: new Map() };
    const subscribe = vi.fn();
    const release = attachWatch(registry, { subId: null }, port, subscribe);
    expect(subscribe).not.toHaveBeenCalled();
    release();
    expect(port.sent).toEqual([]);
  });

  it("forgets a live subscription without an unsubscribe frame once the socket closed", () => {
    const port = fakePort();
    const registry: WatchRegistry<{ subId: string | null }> = { watches: new Set(), subs: new Map() };
    const watch = { subId: null as string | null };
    const release = attachWatch(registry, watch, port, (w) => { w.subId = "s-1"; registry.subs.set("s-1", w); });
    port.open = false;
    release();
    expect(registry.subs.size).toBe(0);
    expect(watch.subId).toBeNull();
    expect(port.sent).toEqual([]);
  });
});

describe("remote panel gate", () => {
  it("allows local scopes and remote scopes on a host with remotePanels", () => {
    expect(remotePanelAllows({}, gate({ remotePanels: false }))).toBe(true);
    expect(remotePanelAllows({ machine }, gate())).toBe(true);
  });

  it("holds a remote scope silently until the host answers, then reports an outdated host", () => {
    const onError = vi.fn();
    expect(remotePanelAllows({ machine }, gate({ remotePanels: false, remotePanelsSupported: null }), onError)).toBe(false);
    expect(onError).not.toHaveBeenCalled();
    expect(remotePanelAllows({ machine }, gate({ remotePanels: false, remotePanelsSupported: false }), onError)).toBe(false);
    expect(onError).toHaveBeenCalledWith({ code: "remote_outdated", message: "old host for Studio" });
  });

  it("subscribePanelWatch records and sends a gated subscription", () => {
    const port = fakePort();
    const watch = createVcsBranchWatch({ cwd: "/repo" }, { machine }, vi.fn());
    const registry = { watches: new Set([watch]), subs: new Map() };
    subscribePanelWatch(registry, watch, port, gate(), "vcsb", { machine }, (subId) => vcsBranchSubscribeFrame(subId, watch, { machine }));
    expect(watch.subId).toBe("vcsb-1");
    expect(registry.subs.get("vcsb-1")).toBe(watch);
    expect(port.sent).toEqual([{ type: "subscribe_vcs_branch", subId: "vcsb-1", cwd: "/repo", machine }]);
    const blocked = createVcsBranchWatch({ cwd: "/other" }, { machine }, vi.fn());
    subscribePanelWatch(registry, blocked, port, gate({ remotePanels: false, remotePanelsSupported: false }), "vcsb", { machine }, () => { throw new Error("must not build"); });
    expect(blocked.subId).toBeNull();
    expect(port.sent).toHaveLength(1);
  });
});

describe("subscription frames", () => {
  it("builds pull request, VCS status and preview frame subscriptions without undefined fields", () => {
    const pullRequest = { number: 7 } as never;
    const pr = createPullRequestWatch({ cwd: "/r", pullRequest }, { threadId: "t1" }, vi.fn());
    expect(pr).not.toHaveProperty("onError");
    expect(pr).not.toHaveProperty("machine");
    expect(pullRequestSubscribeFrame("pr-1", pr, { threadId: "t1" })).toEqual({ type: "subscribe_pull_request", subId: "pr-1", cwd: "/r", pullRequest, threadId: "t1" });

    const vcs = createVcsStatusWatch({ cwd: "/r", includePr: true }, {}, vi.fn());
    expect(vcsStatusSubscribeFrame("vcs-1", vcs, {})).toEqual({ type: "subscribe_vcs_status", subId: "vcs-1", cwd: "/r", includePr: true });

    const preview = createPreviewFrameWatch({ threadId: "raw", surface: "browser", maxWidth: 640 }, { threadId: "card", machine }, vi.fn());
    expect(preview.remoteMachine).toEqual(machine);
    expect(preview).not.toHaveProperty("onDisconnect");
    expect(previewFramesSubscribeFrame("pf-1", preview)).toEqual({ type: "subscribe_preview_frames", subId: "pf-1", threadId: "card", machine, surface: "browser", maxWidth: 640 });
    const frameCap = { dpr: 2, maxWidth: 1920, maxBytes: 262144 };
    const hd = createPreviewFrameWatch({ threadId: "t", surface: "browser", maxWidth: 1920, frameCap }, { threadId: "t" }, vi.fn());
    expect(previewFramesSubscribeFrame("pf-3", hd)).toEqual({ type: "subscribe_preview_frames", subId: "pf-3", threadId: "t", surface: "browser", maxWidth: 1920, frameCap });
    const local = createPreviewFrameWatch({ threadId: "t" }, { threadId: "t" }, vi.fn());
    expect(local.remoteMachine).toBeNull();
    expect(previewFramesSubscribeFrame("pf-2", local)).toEqual({ type: "subscribe_preview_frames", subId: "pf-2", threadId: "t" });
  });
});

describe("computer use and live view commands", () => {
  it("drops a blank stop reason and keeps a real one", () => {
    expect(stopComputerUseBody("  ")).toEqual({ type: "stop_computer_use" });
    expect(stopComputerUseBody("runaway")).toEqual({ type: "stop_computer_use", reason: "runaway" });
    expect(listDesktopAppsBody()).toEqual({ type: "list_desktop_apps" });
    expect(listDesktopAppsBody("t1")).toEqual({ type: "list_desktop_apps", threadId: "t1" });
  });

  it("copies keybinding rules and sends ifAbsent only when true", () => {
    const rules = [{ key: "mod+k", command: "palette" }] as never[];
    const body = keybindingsSaveBody(rules);
    expect(body).toEqual({ type: "keybindings_save", rules });
    expect(body.rules[0]).not.toBe(rules[0]);
    expect(keybindingsSaveBody(rules, { ifAbsent: false })).not.toHaveProperty("ifAbsent");
    expect(keybindingsSaveBody(rules, { ifAbsent: true })).toHaveProperty("ifAbsent", true);
  });

  it("builds live view control and input frames for the resolved target", () => {
    expect(liveViewControlBody("live_view_take_control", { threadId: "c", machine }, { threadId: "k", surface: "browser", tabId: 3 as never })).toEqual({
      type: "live_view_take_control", threadId: "c", machine, surface: "browser", tabId: 3,
    });
    const event = { kind: "reload" } as never;
    expect(liveViewInputFrame("r1", { threadId: "c" }, { threadId: "c", surface: "desktop", event })).toEqual({
      type: "live_view_input", reqId: "r1", threadId: "c", surface: "desktop", event,
    });
    expect(
      liveViewNavigateBody({ threadId: "c", machine }, { threadId: "k", tabId: "tab-1", url: "https://example.com", openNewTab: true }),
    ).toEqual({
      type: "live_view_navigate",
      threadId: "c",
      machine,
      tabId: "tab-1",
      url: "https://example.com",
      openNewTab: true,
    });
    expect(liveViewNavigateBody({ threadId: "c" }, { threadId: "c", url: "https://example.com" })).toEqual({
      type: "live_view_navigate",
      threadId: "c",
      url: "https://example.com",
    });
  });

  it("reads liveViewControl only from a successful answer", () => {
    const control = { holder: "me" } as never;
    const ok = { type: "command_result", reqId: "r", ok: true, value: { liveViewControl: control } } as unknown as CommandResult;
    const failed = { type: "command_result", reqId: "r", ok: false, value: { liveViewControl: control } } as unknown as CommandResult;
    expect(liveViewControlOf(ok)).toBe(control);
    expect(liveViewControlOf(failed)).toBeNull();
  });

  it("keeps notifying after a listener throws and reports the error", () => {
    const report = vi.fn();
    const seen: number[] = [];
    notifyListeners([() => { throw new Error("boom"); }, (v: number) => seen.push(v)], 4, report);
    expect(seen).toEqual([4]);
    expect(report).toHaveBeenCalledTimes(1);
  });
});
