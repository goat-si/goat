// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/state/threads.ts @916b5cc. GOAT 2 threads come from the host log (seam goat2/timeline), not v1 thread atoms: no deferred work to page in, no live subagent details; (G6) the inbox's two answer commands.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import * as Cause from "effect/Cause";
import { Atom, AsyncResult } from "effect/reactivity";
import type { AtomCommand } from "~/lib/atomCommands.ts";
import type { EnvironmentId, ScopedThreadRef } from "@goat2/contracts";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { currentGoat2InboxPort, currentGoat2InboxSource, type Goat2InboxResolve } from "../inbox/source";
import { dockRequests, KNOWN_APPROVAL_DECISIONS, resolveBody } from "../dock/requests";
import type * as DateTime from "effect/DateTime";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { timelineHostAtom } from "../timeline/hostItems.ts";
import { recordLocalThreadOpen } from "./threadOpens";
import { goat2RefsUnavailable } from "./vcs";
import { findThreadCard } from "../host/threadIdentity";
import { webT } from "../i18n/index.ts";

const noHistory = new Error("GOAT 2 replays the whole thread; there is no earlier history to load.");

// Lane F, gap G6: the decision inbox answers a thread's approval or question with v1's respondToApproval /
// respondToUserInput (v1 threadCommands.ts:488-499; inputs as v1's useDecisionInbox.ts sends them). GOAT 2 sends them as
// resolve_request through the inbox port (seam goat2/inbox/source.ts), which the workspace's InboxBridge installs, with
// the composer dock's bodies: an approval's decision is the outcome; a question's answers go through the dock's
// resolveBody (a bot decision answers decided + optionId, a resend ask resend / dropped). A request whose waiting item
// is not loaded cannot be answered here (as in the dock) and says to open the thread.
type RespondInput<T> = {
  readonly environmentId: EnvironmentId;
  readonly input: { readonly threadId: string; readonly requestId: string } & T;
};
const openTheThread = () => webT("appError.answerInThread");
function respond<T>(label: string, toResolve: (input: RespondInput<T>["input"]) => Goat2InboxResolve | string): AtomCommand<RespondInput<T>, void, Error> {
  return {
    label,
    run: async (_registry, { environmentId, input }) => {
      const port = currentGoat2InboxPort();
      if (environmentId !== GOAT2_ENVIRONMENT_ID || port === null) return AsyncResult.failure(Cause.fail(new Error(webT("thread.action.notConnected"))));
      const body = toResolve(input);
      if (typeof body === "string") return AsyncResult.failure(Cause.fail(new Error(body)));
      const result = await port.resolve(body);
      return result.ok ? AsyncResult.success(undefined) : AsyncResult.failure(Cause.fail(new Error(result.message)));
    },
  };
}

export const threadEnvironment: {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any -- v1 threadEnvironment.loadEarlierHistory seam accepts opaque pagination input
  readonly loadEarlierHistory: AtomCommand<any, { readonly _tag: "error" }, Error>;
  readonly respondToApproval: AtomCommand<RespondInput<{ readonly decision: string }>, void, Error>;
  readonly respondToUserInput: AtomCommand<RespondInput<{ readonly answers: Readonly<Record<string, unknown>> }>, void, Error>;
  // Lane F (BranchToolbar): session stop and branch metadata acknowledgment for a started thread.
  readonly stopSession: AtomCommand<{ readonly environmentId: EnvironmentId; readonly input: unknown }, void, Error>;
  readonly updateMetadata: AtomCommand<{ readonly environmentId: EnvironmentId; readonly input: unknown }, void, Error>;
  // G20 (CommandPaletteThreadItems): records a palette search pick visit; GOAT 2 tracks read baselines locally.
  readonly visit: AtomCommand<{ readonly environmentId: EnvironmentId; readonly input: unknown }, void, Error>;
} = {
  loadEarlierHistory: {
    label: "thread:load-earlier-history",
    run: async () => AsyncResult.failure(Cause.fail(noHistory)),
  },
  respondToApproval: respond("environment-data:commands:thread:respond-to-approval", (input) =>
    KNOWN_APPROVAL_DECISIONS.has(input.decision)
      ? { threadId: input.threadId, requestId: input.requestId, outcome: input.decision }
      : openTheThread()),
  respondToUserInput: respond("environment-data:commands:thread:respond-to-user-input", (input) => {
    const thread = currentGoat2InboxSource().threads[input.threadId];
    if (!thread) return openTheThread();
    // A decision takes typed words only when the host does (host_status decisionFreeText).
    const decisionFreeText = appAtomRegistry.get(timelineHostAtom)?.decisionFreeText() === true;
    const body = resolveBody(input.requestId, { ...input.answers }, dockRequests(thread.open, thread.items, { decisionFreeText }));
    return body ? { threadId: input.threadId, requestId: input.requestId, ...body } : openTheThread();
  }),
  stopSession: {
    label: "environment-data:commands:thread:stop-session",
    run: async (_registry, { environmentId, input }) => {
      if (environmentId !== GOAT2_ENVIRONMENT_ID) {
        return AsyncResult.failure(Cause.fail(new Error(webT("appError.environmentUnknown"))));
      }
      const threadId =
        input &&
        typeof input === "object" &&
        "threadId" in input &&
        typeof (input as { readonly threadId?: unknown }).threadId === "string" &&
        (input as { readonly threadId: string }).threadId.length > 0
          ? (input as { readonly threadId: string }).threadId
          : null;
      if (threadId === null) {
        return AsyncResult.failure(Cause.fail(new Error("Missing thread ID.")));
      }
      const client = appAtomRegistry.get(timelineHostAtom);
      if (client === null || client.getSnapshot().connection !== "open") {
        return AsyncResult.failure(Cause.fail(new Error(webT("thread.action.notConnected"))));
      }
      const result = await client.command({ type: "stop_thread", threadId });
      return result.ok
        ? AsyncResult.success(undefined)
        : AsyncResult.failure(
            Cause.fail(new Error(result.error?.message ?? webT("appError.stopSessionFailed"))),
          );
    },
  },
  updateMetadata: {
    label: "environment-data:commands:thread:update-metadata",
    run: async (_registry, { environmentId, input }) => {
      if (environmentId === GOAT2_ENVIRONMENT_ID && input && typeof input === "object") {
        const metadata = input as Record<string, unknown>;
        const client = appAtomRegistry.get(timelineHostAtom);
        if (client && client.getSnapshot().connection === "open" &&
            typeof metadata.threadId === "string" && typeof metadata.branch === "string" &&
            Object.keys(metadata).every((key) => ["threadId", "branch", "worktreePath"].includes(key))) {
          const card = findThreadCard(client.getSnapshot().state.cards, metadata.threadId);
          if (card?.workspace?.branch === metadata.branch &&
              (metadata.worktreePath === undefined || metadata.worktreePath === card.workspace.worktreePath)) {
            return AsyncResult.success(undefined);
          }
          if (card && (typeof metadata.worktreePath === "string" || metadata.worktreePath === null) &&
              metadata.worktreePath !== (card.workspace?.worktreePath ?? null)) {
            const workspaceStrategy = metadata.worktreePath === null
              ? { type: "root" as const, branch: metadata.branch }
              : { type: "existing_worktree" as const, worktreePath: metadata.worktreePath, branch: metadata.branch };
            const result = await client.command({ type: "change_thread_workspace", threadId: card.id,
              workspaceStrategy, expectedWorktreePath: card.workspace?.worktreePath ?? null, expectedBranch: card.workspace?.branch ?? null,
              ...(card.machine ? { machine: card.machine } : {}) });
            return result.ok ? AsyncResult.success(undefined)
              : AsyncResult.failure(Cause.fail(new Error(result.error?.message ?? webT("appError.changeWorktreeFailed"))));
          }
        }
      }
      return AsyncResult.failure(Cause.fail(new Error(goat2RefsUnavailable())));
    },
  },
  visit: {
    label: "environment-data:commands:thread:visit",
    run: async (_registry, { environmentId, input }) => {
      if (environmentId === GOAT2_ENVIRONMENT_ID && input && typeof input === "object") {
        const record = input as {
          readonly threadId?: unknown;
          readonly opened?: unknown;
          readonly searchQuery?: unknown;
        };
        const threadId =
          typeof record.threadId === "string" && record.threadId.length > 0
            ? record.threadId
            : null;
        const searchQuery =
          typeof record.searchQuery === "string" && record.searchQuery.trim().length > 0
            ? record.searchQuery
            : undefined;
        if (threadId !== null && (record.opened === true || searchQuery !== undefined)) {
          recordLocalThreadOpen(threadId, Date.now(), searchQuery);
        }
      }
      return AsyncResult.success(undefined);
    },
  },
};

interface Goat2LiveSubagent {
  readonly id: string;
  // eslint-disable-next-line @typescript-eslint/no-explicit-any -- v1 live subagent status union varies across provider adapters
  readonly status: any;
  readonly startedAt: DateTime.Utc | null;
  readonly completedAt: DateTime.Utc | null;
}
const noThread = Atom.make<{ readonly projection: { readonly subagents?: ReadonlyArray<Goat2LiveSubagent> } } | null>(null);

export const environmentThreadDetails = {
  threadAtom: (_ref: ScopedThreadRef) => noThread,
} as const;
