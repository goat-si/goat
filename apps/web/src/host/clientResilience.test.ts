import { afterEach, describe, expect, it, vi } from "vitest";
import type { ClientFrame, HostFrame } from "@goat2/contracts-rs";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import type { ConnectionState, Transport } from "./transport.ts";

function makeHarness() {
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
  return {
    client,
    sent,
    open: () => stateCb?.("open"),
    close: () => stateCb?.("closed"),
    emit: (frame: HostFrame) => frameCb?.(frame),
  };
}

afterEach(() => {
  vi.useRealTimers();
});

describe("HostClient live resilience", () => {
  it("correlates commit lists and propagates host errors", async () => {
    const h = makeHarness();
    h.open();
    const pending = h.client.vcsCommits({ threadId: "t1", runId: "r1" });
    const req = h.sent.find((f) => f.type === "vcs_commits");
    expect(req).toMatchObject({ threadId: "t1", runId: "r1" });
    if (!req || req.type !== "vcs_commits") throw new Error("missing request");
    const list = { commits: [{ sha: "abc", subject: "change", author: "author", committedAt: "2026-01-01", parents: [] }], truncated: false };
    h.emit({ type: "vcs_commits", reqId: req.reqId, threadId: "t1", list });
    await expect(pending).resolves.toEqual(list);
    const failed = h.client.vcsCommits({ threadId: "t1" });
    const last = h.sent[h.sent.length - 1]!;
    if (last.type !== "vcs_commits") throw new Error("missing request");
    h.emit({ type: "error", reqId: last.reqId, code: "not_available", message: "unsupported" });
    await expect(failed).rejects.toThrow("unsupported");
  });
  it("handles pullRequestSubs error frames, propagates to onError, and cleans up subId", () => {
    const h = makeHarness();
    h.open();

    const errors: Array<{ readonly code: string; readonly message: string }> = [];
    const details: unknown[] = [];
    const unsub = h.client.subscribePullRequest(
      {
        cwd: "/repo",
        pullRequest: { host: "github.com", repository: "goat-si/goat", number: 42 },
      },
      (detail) => details.push(detail),
      (error) => errors.push(error),
    );

    const subFrame = h.sent.find((f) => f.type === "subscribe_pull_request");
    expect(subFrame).toBeDefined();
    if (subFrame?.type === "subscribe_pull_request") {
      h.emit({
        type: "error",
        subId: subFrame.subId,
        code: "not_available",
        message: "Forge polling refused",
      });
    }

    expect(errors).toEqual([{ code: "not_available", message: "Forge polling refused" }]);
    expect(details).toHaveLength(0);

    // Late frames for the closed subId are ignored, and unsubscribing does not emit an orphan unsubscribe.
    if (subFrame?.type === "subscribe_pull_request") {
      h.emit({
        type: "error",
        subId: subFrame.subId,
        code: "internal",
        message: "Duplicate error",
      });
    }
    expect(errors).toHaveLength(1);

    const unsubCountBefore = h.sent.filter((f) => f.type === "unsubscribe").length;
    unsub();
    expect(h.sent.filter((f) => f.type === "unsubscribe")).toHaveLength(unsubCountBefore);
  });

  it("handles pullRequestSubs error frames cleanly even when no onError callback is given", () => {
    const h = makeHarness();
    h.open();

    const unsub = h.client.subscribePullRequest(
      {
        cwd: "/repo",
        pullRequest: { host: "github.com", repository: "goat-si/goat", number: 99 },
      },
      () => {},
    );
    const subFrame = h.sent.find((f) => f.type === "subscribe_pull_request");
    expect(subFrame).toBeDefined();
    if (subFrame?.type === "subscribe_pull_request") {
      expect(() =>
        h.emit({
          type: "error",
          subId: subFrame.subId,
          code: "forbidden",
          message: "Access denied",
        }),
      ).not.toThrow();
    }
    unsub();
    expect(h.sent.filter((f) => f.type === "unsubscribe")).toHaveLength(0);
  });

  it("rejects hung vcsDiff and vcsPatch requests after bounded timeout", async () => {
    vi.useFakeTimers();
    const h = makeHarness();
    h.open();
    expect(h.client.vcsTimeoutMs).toBe(30_000);

    const diffPromise = h.client.vcsDiff({
      threadId: "t1",
      scope: "uncommitted",
      ignoreWhitespace: true,
    });
    const patchPromise = h.client.vcsPatch({
      threadId: "t1",
      from: "1".repeat(40),
      to: "2".repeat(40),
      paths: ["README.md"],
      ignoreWhitespace: true,
    });
    const fileContentsPromise = h.client.vcsDiffFileContents({
      threadId: "t1",
      from: "1".repeat(40),
      to: "2".repeat(40),
      oldPath: "README.md",
      newPath: "README.md",
      changeType: "change",
    });
    const commitsPromise = h.client.vcsCommits({ threadId: "t1" });

    const diffRejection = expect(diffPromise).rejects.toThrow(/timed out/i);
    const patchRejection = expect(patchPromise).rejects.toThrow(/timed out/i);
    const fileContentsRejection = expect(fileContentsPromise).rejects.toThrow(/timed out/i);
    const commitsRejection = expect(commitsPromise).rejects.toThrow(/timed out/i);

    await vi.advanceTimersByTimeAsync(30_000);
    await diffRejection;
    await patchRejection;
    await fileContentsRejection;
    await commitsRejection;
  });

  it("resolves vcsDiff before timeout and clears its timer cleanly", async () => {
    vi.useFakeTimers();
    const h = makeHarness();
    h.open();

    const diffPromise = h.client.vcsDiff({
      threadId: "t1",
      scope: "uncommitted",
      ignoreWhitespace: true,
    });
    const req = h.sent.find((f) => f.type === "vcs_diff");
    expect(req).toBeDefined();
    if (req?.type === "vcs_diff") {
      h.emit({
        type: "vcs_diff",
        reqId: req.reqId,
        threadId: "t1",
        diff: {
          scope: "uncommitted",
          state: "ready",
          from: "1".repeat(40),
          to: "2".repeat(40),
          files: [],
          totals: { count: 0, additions: 0, deletions: 0 },
          turns: [],
        },
      });
    }
    const result = await diffPromise;
    expect(result.scope).toBe("uncommitted");

    // Advancing past vcsTimeoutMs does not cause unhandled rejections.
    await vi.advanceTimersByTimeAsync(35_000);
  });

  it("notifies onWorkspaceChanged listeners with watch cwd when workspace_changed arrives", () => {
    const h = makeHarness();
    h.open();

    const changedCwds: string[] = [];
    const stopListener = h.client.onWorkspaceChanged((cwd) => changedCwds.push(cwd));
    const watch = h.client.watchWorkspace("/work/project-a", [""], () => {});
    const subFrame = h.sent.find((f) => f.type === "subscribe_workspace");
    expect(subFrame).toBeDefined();
    if (subFrame?.type === "subscribe_workspace") {
      h.emit({ type: "workspace_changed", subId: subFrame.subId, directories: [""] });
    }
    expect(changedCwds).toEqual(["/work/project-a"]);

    stopListener();
    watch.close();
  });
});
