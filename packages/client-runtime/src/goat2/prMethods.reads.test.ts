import { describe, expect, it } from "@effect/vitest";
import { ProjectId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import { getGoat2PullRequestTimeline, getGoat2PullRequestDiff, getGoat2PullRequestDiffFileContents, getGoat2PullRequestLinkedThreads, registerGoat2PrReadMethods } from "./prMethods.reads.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { recordGoat2ProjectRoot } from "./threadRegistry.ts";
import { makeGoat2Wire } from "./wire.ts";

const input = { projectId: ProjectId.make("p"), host: "github.com", repository: "a/b", number: 7 };
const timeline = { comments: [], commentCount: 0, commentsTruncated: false, reviewThreads: [], commits: [{ oid: "abc", messageHeadline: "title", committedDate: "date" }] };
const diff = { patch: "patch", truncated: false, nextCursor: null };
const contents = { oldContents: "old", newContents: "new" };
const linked = { threads: [{ id: "t1", projectId: "p", title: "Thread", archivedAt: null }] };
const linkedWithProjectless = { threads: [{ id: "t0", projectId: null, title: "Projectless", archivedAt: null }, ...linked.threads] };

describe("GOAT 2 PR read adapters", () => {
  it("exports handlers without modifying the registered method map", () => {
    expect(Object.keys(registerGoat2PrReadMethods()).sort()).toEqual(["pullRequests.activity", "pullRequests.filesViewed", "pullRequests.diff", "pullRequests.diffFileContents", "pullRequests.linkedThreads"].sort());
  });
  it("forwards all read inputs and maps host results to v1 schemas", async () => {
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const sent: Record<string, unknown>[] = [];
      const host = makeHostDouble({ command: () => undefined, onSend: (frame, { push }) => {
        const request = frame as unknown as Record<string, unknown>;
        const kind = String(request.type);
        const field = ({ pull_request_timeline: "pullRequestTimeline", pull_request_diff: "pullRequestDiff", pull_request_diff_file_contents: "pullRequestDiffFileContents", pull_request_linked_threads: "pullRequestLinkedThreads" } as Record<string, string>)[kind];
        if (!field) return;
        sent.push(request);
        const value = ({ pullRequestTimeline: timeline, pullRequestDiff: diff, pullRequestDiffFileContents: contents, pullRequestLinkedThreads: linkedWithProjectless } as Record<string, unknown>)[field];
        push({ type: "command_result", reqId: request.reqId, ok: true, value: { [field]: value } });
      } });
      const wire = yield* makeGoat2Wire(host.socket); yield* wire.hello;
      recordGoat2ProjectRoot(wire, "p", "/repo");
      const activity = yield* getGoat2PullRequestTimeline(wire, input);
      const page = yield* getGoat2PullRequestDiff(wire, { ...input, cursor: "c", commit: "abc", path: "src/a", revision: { baseSha: "base", headSha: "head" } });
      const file = yield* getGoat2PullRequestDiffFileContents(wire, { ...input, commit: "abc", changeType: "rename-changed", oldPath: "old", newPath: "new" });
      const threads = yield* getGoat2PullRequestLinkedThreads(wire, input);
      return { activity, page, file, threads, sent };
    })));
    expect(result.activity).toEqual(timeline); expect(result.page).toEqual(diff); expect(result.file).toEqual(contents); expect(result.threads).toEqual(linked);
    expect(result.sent[1]).toMatchObject({ type: "pull_request_diff", cwd: "/repo", pullRequest: { host: "github.com", repository: "a/b", number: 7 }, cursor: "c", commit: "abc", path: "src/a", revision: { baseSha: "base", headSha: "head" } });
    expect(result.sent[2]).toMatchObject({ changeType: "rename-changed", oldPath: "old", newPath: "new", commit: "abc" });
  });
  it("refuses unsupported remote PR reads without sending a frame", async () => {
    const host = makeHostDouble();
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket); yield* wire.hello;
      const methods = registerGoat2PrReadMethods();
      return yield* Effect.flip(methods["pullRequests.activity"](wire, { ...input, threadId: "goat2-remote:node:thread" }));
    })));
    expect(result.detail).toContain("not available");
    expect(host.sent).toHaveLength(0);
  });
  it("rejects missing host results and malformed activity", async () => {
    for (const result of [{}, { pullRequestTimeline: { ...timeline, commits: [{ oid: "", messageHeadline: "bad", committedDate: "date" }] } }]) {
      const error = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
        const host = makeHostDouble({ command: () => undefined, onSend: (frame, { push }) => {
          const raw = frame as unknown as Record<string, unknown>;
          if (raw.type === "pull_request_timeline") push({ type: "command_result", reqId: raw.reqId, ok: true, value: result });
        } });
        const wire = yield* makeGoat2Wire(host.socket); yield* wire.hello;
        recordGoat2ProjectRoot(wire, "p", "/repo");
        return yield* Effect.flip(getGoat2PullRequestTimeline(wire, input));
      })));
      expect(error._tag).toBe("PullRequestOperationError");
    }
  });
  it("rejects malformed linked rows instead of hiding them", async () => {
    const error = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const host = makeHostDouble({ command: () => undefined, onSend: (frame, { push }) => {
        if (frame.type === "pull_request_linked_threads") push({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestLinkedThreads: { threads: [{ id: "t", title: "bad", archivedAt: null }] } } });
      } });
      const wire = yield* makeGoat2Wire(host.socket); yield* wire.hello;
      recordGoat2ProjectRoot(wire, "p", "/repo");
      return yield* Effect.flip(getGoat2PullRequestLinkedThreads(wire, input));
    })));
    expect(error._tag).toBe("PullRequestOperationError");
  });
});

it("does not read another viewer's marks when the host cannot check the expected account", async () => {
  const host = makeHostDouble({ command: () => ({
    type: "command_result", ok: true, value: { pullRequestViewedFiles: { files: [], truncated: false } },
  }) });
  const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const wire = yield* makeGoat2Wire(host.socket);
    yield* wire.hello;
    recordGoat2ProjectRoot(wire, "p", "/repo");
    return yield* Effect.exit(registerGoat2PrReadMethods()["pullRequests.filesViewed"](wire, {
      ...input, expectedAccountId: "different-viewer",
    }));
  })));
  expect(host.sent).toHaveLength(0);
  expect(result._tag).toBe("Failure");
});
