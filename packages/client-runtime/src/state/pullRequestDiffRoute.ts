import { PullRequestOperationError, type PullRequestDiffInput, type PullRequestDiffResult } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import type * as RpcClientError from "effect/rpc/RpcClientError";
import type { PreparedConnection } from "../connection/model.ts";
import type { RpcSession } from "../rpc/session.ts";
import type { PullRequestDiffLoader, PullRequestDiffLoadError } from "./pullRequestDiffHttp.ts";

/** GOAT 2 serves diffs on the session; v1 environments keep their authenticated HTTP loader. */
export function loadPullRequestDiffForConnection(
  prepared: PreparedConnection,
  session: RpcSession | null,
  loader: PullRequestDiffLoader["Service"],
  input: PullRequestDiffInput,
): Effect.Effect<PullRequestDiffResult, PullRequestDiffLoadError | PullRequestOperationError | RpcClientError.RpcClientError> {
  if (prepared.target._tag !== "Goat2PenConnectionTarget") return loader.load(prepared, input);
  if (session === null) return Effect.fail(new PullRequestOperationError({ operation: "diff", detail: "The environment session is not ready." }));
  const client = session.client as unknown as Record<string, (input: PullRequestDiffInput) => Effect.Effect<PullRequestDiffResult, PullRequestOperationError | RpcClientError.RpcClientError>>;
  return client["pullRequests.diff"]!(input);
}
