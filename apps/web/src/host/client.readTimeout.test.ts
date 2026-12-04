import { describe, expect, it, vi } from "vitest";
import type { ClientFrame, HostFrame } from "@goat2/contracts-rs";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import type { ConnectionState, Transport } from "./transport.ts";

class ScriptedTransport implements Transport {
  state: ConnectionState = "closed";
  readonly sent: ClientFrame[] = [];
  private frameCb: ((f: HostFrame) => void) | null = null;
  private stateCb: ((s: ConnectionState) => void) | null = null;

  send(frame: ClientFrame) {
    this.sent.push(frame);
  }
  onFrame(cb: (f: HostFrame) => void) {
    this.frameCb = cb;
    return () => {
      this.frameCb = null;
    };
  }
  onState(cb: (s: ConnectionState) => void) {
    this.stateCb = cb;
    return () => {
      this.stateCb = null;
    };
  }
  open() {
    this.state = "open";
    this.stateCb?.("open");
  }
  close() {
    this.state = "closed";
    this.stateCb?.("closed");
  }
  emit(frame: HostFrame) {
    this.frameCb?.(frame);
  }
}

describe("HostClient read-only timeouts and DF3 pending retention", () => {
  it("classifies app lists as reads through both paths while revocation remains a write", async () => {
    vi.useFakeTimers();
    try {
      const transport = new ScriptedTransport();
      const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
      transport.open();
      const direct = client.command({ type: "list_computer_use_apps", threadId: "t-1" });
      const wrapped = client.listComputerUseApps("t-1");
      const revoke = client.revokeComputerUseApp("t-1", "Notes");
      await vi.advanceTimersByTimeAsync(15_000);
      expect(await direct).toMatchObject({ ok: false, error: { code: "timeout", retryable: true } });
      expect(await wrapped).toMatchObject({ ok: false, error: { code: "timeout", retryable: true } });
      expect(await revoke).toMatchObject({ ok: false, error: { code: "unknown_outcome", retryable: false } });
      client.close();
    } finally {
      vi.useRealTimers();
    }
  });

  it("retains gitStatus in pending while connected (like fork_thread) without discarding late replies or resending", async () => {
    vi.useFakeTimers();
    try {
      const transport = new ScriptedTransport();
      const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
      transport.open();

      const statusPromise = client.gitStatus({ cwd: "/repo", includePr: true }, "git-status-key");
      const frame = transport.sent.find((f) => f.type === "git_status");
      expect(frame?.type).toBe("git_status");

      // Past both the 15s command deadline and 30s VCS deadline: stays pending while connected.
      await vi.advanceTimersByTimeAsync(121_000);
      let settled = false;
      void statusPromise.then(() => {
        settled = true;
      });
      await Promise.resolve();
      expect(settled).toBe(false);

      // Late host answer resolves the original request cleanly without resending.
      if (frame?.type === "git_status") {
        transport.emit({
          type: "command_result",
          reqId: frame.reqId,
          ok: true,
          value: {
            gitStatus: {
              isRepo: true,
              refName: "goat2",
              isDefaultRef: true,
              hasUpstream: true,
              hasPrimaryRemote: true,
              aheadCount: 0,
              behindCount: 0,
              aheadOfDefaultCount: 0,
              hasWorkingTreeChanges: false,
              workingTree: { rootPath: "/repo", files: [], insertions: 0, deletions: 0 },
              pr: null,
            },
          },
        } as HostFrame);
      }
      const result = await statusPromise;
      expect(result.ok).toBe(true);
      expect(result.value?.gitStatus?.refName).toBe("goat2");
      expect(transport.sent.filter((f) => f.type === "git_status")).toHaveLength(1);

      // On disconnect, a retained read resolves with retryable unavailable/disconnected (never write unknown_outcome).
      const disconnectedPromise = client.gitStatus({ cwd: "/repo", includePr: false });
      transport.close();
      const disconnected = await disconnectedPromise;
      expect(disconnected.ok).toBe(false);
      expect(disconnected.error?.code).toBe("unavailable");
      expect(disconnected.error?.reason).toBe("disconnected");
      expect(disconnected.error?.retryable).toBe(true);
      expect(disconnected.error?.message).not.toContain("may still apply");
    } finally {
      vi.useRealTimers();
    }
  });

  it("uses 30s vcsTimeoutMs and retryable read timeout for bounded VCS reads while keeping 15s write unknown_outcome", async () => {
    vi.useFakeTimers();
    try {
      const transport = new ScriptedTransport();
      const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
      transport.open();

      // Git actions, worktree removal and thread deletion stay pending while connected (lateMutations.test.ts);
      // other writes keep the 15s bound.
      const writePromise = client.command({ type: "archive_thread", threadId: "t1", archived: true });
      const refsPromise = client.listRefs({ cwd: "/repo" });

      // At 15s: write times out with unknown_outcome ("it may still apply"), while listRefs (30s vcsTimeoutMs) keeps waiting.
      await vi.advanceTimersByTimeAsync(15_000);
      const writeResult = await writePromise;
      expect(writeResult.ok).toBe(false);
      expect(writeResult.error?.code).toBe("unknown_outcome");
      expect(writeResult.error?.retryable).toBe(false);
      expect(writeResult.error?.message).toContain("it may still apply");

      let refsSettled = false;
      void refsPromise.then(() => {
        refsSettled = true;
      });
      await Promise.resolve();
      expect(refsSettled).toBe(false);

      // At 30s: listRefs times out with a retryable read-specific timeout, never "it may still apply".
      await vi.advanceTimersByTimeAsync(15_000);
      const refsResult = await refsPromise;
      expect(refsResult.ok).toBe(false);
      if (!refsResult.ok) {
        expect(refsResult.error.code).toBe("timeout");
        expect(refsResult.error.reason).toBe("no_answer");
        expect(refsResult.error.retryable).toBe(true);
        expect(refsResult.error.message).not.toContain("may still apply");
      }
    } finally {
      vi.useRealTimers();
    }
  });
});
