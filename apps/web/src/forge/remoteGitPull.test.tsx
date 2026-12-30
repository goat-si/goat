// @vitest-environment jsdom
// goat2_git_sync wiring: Git Pull on a thread that lives on another machine goes to its owner (git_pull is OWNER in
// packages/contracts-rs/src/remoteThreadOps.ts; host peer panel route, crates/goat2-host/tests/remote_panels.rs).
// GOAT 1 offers Pull only as the contextual quick action (GitActionsControl.logic.ts:319 @ 916b5ccc1b2).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, beforeAll } from "vitest";
import GitActionsControl from "../components/GitActionsControl.tsx";
import type { HostFrame, ThreadCard } from "@goat2/contracts-rs";
import { installRemoteGitDom, remoteGitClient } from "./testing/forgePortTestHarness.ts";
import { demoWorld } from "../host/demoWorld";
import { HostProvider } from "../host/HostProvider";
import { useRightPanelStore } from "../rightPanelStore";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";
import { V1I18n } from "../i18n";
import { V1StartedThreadCanvas, V1StartedThreadDetailsProvider, V1ThreadDetailsPopover } from "../details/V1ThreadDetailsPopover";

// Loaded ahead, as the idle page does (markdownPrewarm.ts).
beforeAll(() => GitActionsControl.preload());

installRemoteGitDom();

const machine = { nodeId: "remote-node", name: "mac-studio" };
const base = Object.values(demoWorld().threads)[0]!.card;
const remoteCard: ThreadCard = { ...base, id: "remote-thread", machine, engine: { ...base.engine, cwd: "/repo" } };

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
    const { client, transport } = remoteGitClient(remoteCard, { forge: true, remotePanels: true, gitPull: true }, (frame, emit) => {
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
