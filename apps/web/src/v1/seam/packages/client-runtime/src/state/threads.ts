// Seam (lane F, gap G6) for v1 packages/client-runtime/src/state/threads.ts @916b5ccc1b2: v1's environment thread runtime
// (RPC streams, retained thread state) is not carried; GOAT 2 threads come from the host log. Lifted code reads only the
// thread-state types, copied from v1 threadState.ts:6-19 (history kept opaque: GOAT 2 has no v1 history metadata).
// P3-T wp5b: parseCodexFeedbackCommand (threadFeedback.ts:22-29, re-exported by threads.ts:1073), verbatim, for the lifted
// composerSideChatPresentation.ts; v1's feedback upload is not carried (GOAT 2's composer offers no /feedback).
import type { OrchestrationV2ThreadProjection } from "@goat/contracts";
import type * as Option from "effect/Option";

export type EnvironmentThreadStatus = "empty" | "cached" | "synchronizing" | "live" | "deleted";

export interface EnvironmentThreadState {
  readonly data: Option.Option<OrchestrationV2ThreadProjection>;
  readonly status: EnvironmentThreadStatus;
  readonly error: Option.Option<string>;
  readonly history: unknown;
  readonly sequence: number;
}

export function parseCodexFeedbackCommand(text: string): { readonly reason?: string } | null {
  const match = /^\/feedback(?:\s+([\s\S]*))?$/iu.exec(text.trim());
  if (!match) {
    return null;
  }
  const reason = match[1]?.trim();
  return reason ? { reason } : {};
}
