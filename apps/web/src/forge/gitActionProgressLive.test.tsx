// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ClientFrame, GitStatusResult, HostFrame } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { V1Boundary } from "../V1Boundary.tsx";
import { installForgePort } from "./forgePort.ts";
import { V1GitActionsControl } from "./V1GitActionsControl.tsx";

function dirtyCommitOnlyStatus(): GitStatusResult {
  return {
    isRepo: true,
    refName: "feature/hook-progress",
    isDefaultRef: false,
    hasUpstream: true,
    hasPrimaryRemote: true,
    aheadCount: 0,
    behindCount: 1,
    aheadOfDefaultCount: 0,
    hasWorkingTreeChanges: true,
    workingTree: {
      rootPath: "/hook-repo",
      files: [{ path: "src/app.ts", insertions: 3, deletions: 1 }],
      insertions: 3,
      deletions: 1,
    },
    pr: null,
  };
}

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      value: () => ({
        matches: false,
        media: "",
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
  }
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  installForgePort(null);
  vi.useRealTimers();
});

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

describe("V1GitActionsControl live hook progress and inline success", () => {
  it("streams phase, hook_started, hook_output, hook_finished and renders inline success in panel mode", async () => {
    vi.useFakeTimers();
    const sent: ClientFrame[] = [];
    let frameCb: ((frame: HostFrame) => void) | null = null;
    let stateCb: ((state: ConnectionState) => void) | null = null;
    const transport: Transport = {
      state: "closed",
      send(frame) {
        sent.push(frame);
      },
      onFrame(cb) {
        frameCb = cb;
        return () => {
          frameCb = null;
        };
      },
      onState(cb) {
        stateCb = cb;
        return () => {
          stateCb = null;
        };
      },
      close() {},
    };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    (stateCb as ((state: ConnectionState) => void) | null)?.("open");

    await act(async () => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <V1Boundary>
            <V1GitActionsControl
              threadId="t-hook-progress"
              gitCwd="/hook-repo"
              displayMode="panel"
            />
          </V1Boundary>
        </HostProvider>,
      );
    });

    for (const sub of sent.filter((f) => f.type === "subscribe_host_status")) {
      if (sub.type === "subscribe_host_status") {
        await act(async () => {
          frameCb?.({ type: "host_status", subId: sub.subId, forge: true, gitTextGeneration: true } as unknown as HostFrame);
        });
      }
    }
    await flush();

    const statusReq = sent.find((f) => f.type === "git_status" && f.includePr === false);
    expect(statusReq?.type).toBe("git_status");
    if (statusReq?.type === "git_status") {
      await act(async () => {
        frameCb?.({
          type: "command_result",
          reqId: statusReq.reqId,
          ok: true,
          value: { gitStatus: dirtyCommitOnlyStatus() },
        } as unknown as HostFrame);
      });
    }
    await flush();

    const commitButton = [...container.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Commit",
    );
    expect(commitButton).toBeDefined();

    await act(async () => {
      commitButton!.click();
    });
    await flush();

    const actionReq = sent.find((f) => f.type === "git_run_action");
    expect(actionReq?.type).toBe("git_run_action");
    if (actionReq?.type !== "git_run_action") return;

    // Host emits phase_started -> hook_started -> hook_output (stdout & stderr) -> hook_finished.
    await act(async () => {
      frameCb?.({
        type: "git_action_progress",
        reqId: actionReq.reqId,
        cwd: "/hook-repo",
        action: "commit",
        event: { kind: "action_started", phases: ["commit"] },
      } as unknown as HostFrame);
      frameCb?.({
        type: "git_action_progress",
        reqId: actionReq.reqId,
        cwd: "/hook-repo",
        action: "commit",
        event: { kind: "phase_started", phase: "commit", label: "Committing..." },
      } as unknown as HostFrame);
    });
    expect(container.querySelector('[role="status"]')?.textContent).toContain("Committing...");

    await act(async () => {
      frameCb?.({
        type: "git_action_progress",
        reqId: actionReq.reqId,
        cwd: "/hook-repo",
        action: "commit",
        event: { kind: "hook_started", hookName: "pre-commit" },
      } as unknown as HostFrame);
      frameCb?.({
        type: "git_action_progress",
        reqId: actionReq.reqId,
        cwd: "/hook-repo",
        action: "commit",
        event: {
          kind: "hook_output",
          hookName: "pre-commit",
          stream: "stdout",
          text: "Running eslint on src/app.ts",
        },
      } as unknown as HostFrame);
    });
    expect(container.querySelector('[role="status"]')?.textContent).toContain("Running pre-commit...");
    expect(container.querySelector('[role="status"]')?.textContent).toContain(
      "Running eslint on src/app.ts",
    );

    await act(async () => {
      frameCb?.({
        type: "git_action_progress",
        reqId: actionReq.reqId,
        cwd: "/hook-repo",
        action: "commit",
        event: {
          kind: "hook_output",
          hookName: "pre-commit",
          stream: "stderr",
          text: "prettier check passed",
        },
      } as unknown as HostFrame);
    });
    expect(container.querySelector('[role="status"]')?.textContent).toContain("prettier check passed");

    // Advance 3s: elapsed counter should appear in panel mode without timing out the action.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3_000);
    });
    expect(container.textContent).toContain("3s");

    await act(async () => {
      frameCb?.({
        type: "git_action_progress",
        reqId: actionReq.reqId,
        cwd: "/hook-repo",
        action: "commit",
        event: {
          kind: "hook_finished",
          hookName: "pre-commit",
          exitCode: 0,
          durationMs: 3100,
        },
      } as unknown as HostFrame);
    });
    expect(container.querySelector('[role="status"]')?.textContent).toContain("Committing...");
    expect(container.querySelector('[role="status"]')?.textContent).not.toContain(
      "prettier check passed",
    );

    // Final command_result resolves -> panel mode renders inline success for 10s.
    await act(async () => {
      frameCb?.({
        type: "command_result",
        reqId: actionReq.reqId,
        ok: true,
        value: {
          gitAction: {
            action: "commit",
            branch: { status: "skipped_not_requested" },
            commit: { status: "created", commitSha: "abc1234", subject: "feat: wire hook progress" },
            push: { status: "skipped_not_requested" },
            pr: { status: "skipped_not_requested" },
          },
        },
      } as unknown as HostFrame);
    });
    await flush();

    expect(container.querySelector('[data-git-actions-control] [role="status"]')?.textContent).toContain("Changes committed");
    expect(container.querySelector('[data-git-actions-control] [role="status"]')?.textContent).toContain(
      "feat: wire hook progress",
    );

    // Inline success clears after 10 seconds.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10_000);
    });
    expect(container.querySelector('[data-git-actions-control] [role="status"]')).toBeNull();
    client.close();
  });
});
