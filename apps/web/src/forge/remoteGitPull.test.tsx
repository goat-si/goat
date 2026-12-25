// @vitest-environment jsdom
// goat2_git_sync wiring: Git Pull on a thread that lives on another machine goes to its owner (git_pull is OWNER in
// packages/contracts-rs/src/remoteThreadOps.ts; host peer panel route, crates/goat2-host/tests/remote_panels.rs).
// GOAT 1 offers Pull only as the contextual quick action (GitActionsControl.logic.ts:319 @ 916b5ccc1b2).
// The transport harness follows details/remoteVersionControl.test.tsx.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, beforeAll } from "vitest";
import GitActionsControl from "../components/GitActionsControl.tsx";
import type { ClientFrame, HostFrame, ThreadCard } from "@goat2/contracts-rs";
import { HostClient } from "../host/client";
import type { ConnectionState, Transport } from "../host/transport";
import { memoryStorage } from "../host/outbox";
import { demoWorld } from "../host/demoWorld";
import { HostProvider } from "../host/HostProvider";
import { threadKey } from "../host/threadIdentity";
import { useRightPanelStore } from "../rightPanelStore";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";
import { V1I18n } from "../i18n";
import { V1StartedThreadCanvas, V1StartedThreadDetailsProvider, V1ThreadDetailsPopover } from "../details/V1ThreadDetailsPopover";

// Loaded ahead, as the idle page does (markdownPrewarm.ts).
beforeAll(() => GitActionsControl.preload());

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class ResizeObserver { observe() {} unobserve() {} disconnect() {} };
}
if (typeof Element !== "undefined" && typeof Element.prototype.getAnimations !== "function") {
  Element.prototype.getAnimations = () => [];
}
if (typeof window !== "undefined" && typeof window.matchMedia !== "function") {
  window.matchMedia = () => ({ matches: false, media: "", onchange: null, addListener: () => {}, removeListener: () => {},
    addEventListener: () => {}, removeEventListener: () => {}, dispatchEvent: () => false }) as MediaQueryList;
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
  send(frame: ClientFrame) { this.sent.push(frame); this.handler(frame, (reply) => this.emit(reply)); }
  onFrame(cb: (frame: HostFrame) => void) { this.frameCbs.add(cb); return () => { this.frameCbs.delete(cb); }; }
  onState(cb: (state: ConnectionState) => void) { this.stateCbs.add(cb); return () => { this.stateCbs.delete(cb); }; }
  open() { this.state = "open"; for (const cb of this.stateCbs) cb("open"); }
  emit(frame: HostFrame) { for (const cb of this.frameCbs) cb(frame); }
  close() { this.state = "closed"; for (const cb of this.stateCbs) cb("closed"); }
}

const machine = { nodeId: "remote-node", name: "mac-studio" };
const base = Object.values(demoWorld().threads)[0]!.card;
const remoteCard: ThreadCard = { ...base, id: "remote-thread", machine, engine: { ...base.engine, cwd: "/repo" } };
const remoteCards = { [threadKey(remoteCard.id, machine)]: remoteCard };

function makeClient(cards: Record<string, ThreadCard>, handler: (frame: ClientFrame, emit: (frame: HostFrame) => void) => void) {
  const transport = new ScriptedTransport((frame, emit) => {
    if (frame.type === "subscribe_host_status") emit({ type: "host_status", subId: frame.subId, forge: true, remotePanels: true, gitPull: true } as HostFrame);
    handler(frame, emit);
  });
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: { load: () => ({ cards, bots: {}, lines: {} }), save: () => {} }, demo: "test" });
  transport.open();
  return { client, transport };
}

afterEach(() => {
  useRightPanelStore.setState({ byThreadKey: {}, threadPanelVisibilityByThreadKey: {} });
});

describe("Git Pull on a thread on another machine (goat2_git_sync wiring)", () => {
  it("the Pull quick action sends one git_pull to the owner machine and rereads its status", async () => {
    const behind = {
      isRepo: true, refName: "feat/remote", isDefaultRef: false, hasUpstream: true, upstreamRef: "origin/feat/remote", hasPrimaryRemote: true,
      aheadCount: 0, behindCount: 1, aheadOfDefaultCount: 0, hasWorkingTreeChanges: false,
      workingTree: { rootPath: "/repo", files: [], insertions: 0, deletions: 0 }, pr: null,
    };
    const { client, transport } = makeClient(remoteCards, (frame, emit) => {
      if (!("reqId" in frame)) return;
      if (frame.type === "git_status") {
        queueMicrotask(() => emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { gitStatus: behind } } as HostFrame));
      } else if (frame.type === "git_pull") {
        queueMicrotask(() => emit({ type: "command_result", reqId: frame.reqId, ok: true,
          value: { gitPull: { status: "pulled", refName: "feat/remote", upstreamRef: "origin/feat/remote" } } } as HostFrame));
      } else if (frame.type === "thread_pull_request") {
        queueMicrotask(() => emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { threadPullRequest: { pullRequest: null } } } as HostFrame));
      }
    });
    const box = document.createElement("div");
    document.body.appendChild(box);
    const root = createRoot(box);
    useRightPanelStore.getState().setThreadPanelOpen(rightPanelThreadRef(remoteCard.id), "inline", true);
    try {
      await act(async () => {
        root.render(
          <V1I18n>
            <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
              <V1StartedThreadDetailsProvider>
                <V1ThreadDetailsPopover threadId={remoteCard.id} card={remoteCard} cards={{ [remoteCard.id]: remoteCard }} />
                <V1StartedThreadCanvas threadId={remoteCard.id} card={remoteCard} cards={{ [remoteCard.id]: remoteCard }}>
                  <div />
                </V1StartedThreadCanvas>
              </V1StartedThreadDetailsProvider>
            </HostProvider>
          </V1I18n>,
        );
        await new Promise((r) => setTimeout(r, 30));
      });
      const toggle = document.querySelector<HTMLButtonElement>('[aria-label="Toggle thread details panel"]')!;
      if (toggle.getAttribute("aria-expanded") !== "true") act(() => toggle.click());
      await act(async () => { await new Promise((r) => setTimeout(r, 30)); });
      const pull = [...document.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent?.trim() === "Pull");
      expect(pull, "Pull quick action").toBeDefined();
      expect(pull!.disabled).toBe(false);
      const statusFrames = transport.sent.filter((f) => f.type === "git_status");
      const statusReads = statusFrames.length;
      const statusCwd = statusFrames[0]?.type === "git_status" ? statusFrames[0].cwd : undefined;
      expect(statusCwd).toBeTruthy();
      // A quick double click pulls once, as the other git actions (the ref guard closes the window before re-render).
      await act(async () => { pull!.click(); pull!.click(); await new Promise((r) => setTimeout(r, 30)); });
      const pulls = transport.sent.filter((f) => f.type === "git_pull");
      expect(pulls).toHaveLength(1);
      // Pull runs in the same folder the status was read from, on the owner machine.
      expect(pulls[0]).toMatchObject({ threadId: "remote-thread", machine, cwd: statusCwd });
      const rereads = transport.sent.filter((f) => f.type === "git_status").slice(statusReads);
      expect(rereads.length).toBeGreaterThan(0);
      for (const frame of rereads) expect(frame).toMatchObject({ threadId: "remote-thread", machine });
    } finally {
      act(() => root.unmount());
      client.close();
      box.remove();
    }
  });
});
