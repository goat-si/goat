import { describe, expect, it } from "vite-plus/test";
import * as Effect from "effect/Effect";
import { loadPullRequestDiffForConnection } from "./pullRequestDiffRoute.ts";

describe("pull request diff connection routing", () => {
  it("uses the GOAT 2 session for a Pen target and the HTTP loader for v1", async () => {
    const calls: string[] = [];
    const result = { patch: "patch", truncated: false, nextCursor: null };
    const session = { client: { "pullRequests.diff": () => { calls.push("wire"); return Effect.succeed(result); } } } as never;
    const input = { projectId: "p", repository: "a/b", number: 1 } as never;
    const loader = { load: () => { calls.push("http"); return Effect.succeed(result); } } as never;
    const goat = { target: { _tag: "Goat2PenConnectionTarget" } } as never;
    const v1 = { target: { _tag: "PrimaryConnectionTarget" } } as never;
    expect(await Effect.runPromise(loadPullRequestDiffForConnection(goat, session, loader, input))).toEqual(result);
    expect(await Effect.runPromise(loadPullRequestDiffForConnection(v1, session, loader, input))).toEqual(result);
    expect(calls).toEqual(["wire", "http"]);
  });
  it("does not fall back to HTTP when the GOAT 2 session is missing", async () => {
    let calls = 0;
    const loader = { load: () => { calls++; return Effect.succeed({ patch: "", truncated: false, nextCursor: null }); } } as never;
    const result = await Effect.runPromise(Effect.flip(loadPullRequestDiffForConnection({ target: { _tag: "Goat2PenConnectionTarget" } } as never, null, loader, {} as never)));
    expect(result._tag).toBe("PullRequestOperationError");
    expect(calls).toBe(0);
  });
});
