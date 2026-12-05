import { useAtomValue } from "@effect/atom-react";
import { AuthOrchestrationOperateScope, type ScopedThreadRef } from "@goat/contracts";
import type { ChildThreadApproval } from "@goat/client-runtime/state/thread-requests";
import { useGT } from "gt-react";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@goat/client-runtime/state/runtime";
import { useState } from "react";
import { useEnvironmentScope } from "../../state/session";
import { childThreadApprovalsAtom, threadEnvironment } from "../../state/threads";
import { useAtomCommand } from "../../state/use-atom-command";
import { ComposerPendingApprovalActions } from "./ComposerPendingApprovalActions";

export function ThreadApprovalCard({
  entry,
  presentation,
}: {
  entry: ChildThreadApproval;
  presentation?: "inspector";
}) {
  const gt = useGT();
  const inspector = presentation === "inspector";
  const title = gt("{member} requests approval", { member: entry.title });
  const canRespond = useEnvironmentScope(entry.thread.environmentId, AuthOrchestrationOperateScope);
  const respond = useAtomCommand(threadEnvironment.respondToApproval, { reportFailure: false });
  const [responding, setResponding] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { approval } = entry;
  return (
    <section
      aria-label={title}
      className={
        inspector
          ? "min-w-0 space-y-3 text-sm"
          : "rounded-lg border border-border bg-background p-3 text-xs"
      }
    >
      <p className="mb-2 font-medium">{title}</p>
      <pre
        className={
          inspector
            ? "max-h-64 overflow-auto whitespace-pre-wrap [overflow-wrap:anywhere] rounded-lg border border-border bg-muted/40 p-3 font-mono text-xs leading-relaxed"
            : "max-h-40 overflow-auto whitespace-pre-wrap break-words font-mono"
        }
      >
        {approval.detail ||
          {
            command: gt("Command"),
            "file-read": gt("File read request"),
            "file-change": gt("File change request"),
            "mcp-elicitation": gt("App access request"),
            permission: gt("Permissions"),
          }[approval.requestKind]}
      </pre>
      {approval.appName ? <p className="mt-2 text-muted-foreground">{approval.appName}</p> : null}
      {approval.responseCapability !== "live" ? (
        <p className="mt-2 text-warning">
          {gt("The provider has stopped. Interrupt or restart the run before responding.")}
        </p>
      ) : null}
      {approval.reason ? <p className="mt-2 text-muted-foreground">{approval.reason}</p> : null}
      {approval.fullAccessOverride ? (
        <p className="mt-2 text-muted-foreground">
          {approval.fullAccessOverride === "ask_rule"
            ? gt(
                "An agent rule requires approval even with full access. Narrow or remove that rule to stop these requests.",
              )
            : gt(
                "The agent requires this safety check even with full access. Review the request before approving it.",
              )}
        </p>
      ) : null}
      <div
        className={
          inspector
            ? "flex flex-wrap justify-end gap-2 border-b border-border pb-4"
            : "mt-2 flex flex-wrap gap-2"
        }
      >
        <ComposerPendingApprovalActions
          requestId={approval.requestId}
          isResponding={responding}
          canRespond={approval.responseCapability === "live"}
          disabled={!canRespond}
          options={approval.options}
          onRespondToApproval={async (requestId, decision) => {
            if (!canRespond || responding) return;
            setResponding(true);
            setError(null);
            const result = await respond({
              environmentId: entry.thread.environmentId,
              input: { threadId: entry.thread.threadId, requestId, decision },
            });
            if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
              const failure = squashAtomCommandFailure(result);
              setError(
                failure instanceof Error
                  ? failure.message
                  : gt("Failed to submit approval decision."),
              );
            }
            setResponding(false);
            return result;
          }}
        />
      </div>
      {error !== null ? (
        <p role="alert" className="mt-2 text-destructive">
          {error}
        </p>
      ) : null}
    </section>
  );
}

export function ChildThreadApprovals({ threadRef }: { threadRef: ScopedThreadRef | null }) {
  const approvals = useAtomValue(childThreadApprovalsAtom(threadRef));
  if (approvals.length === 0) return null;
  return (
    <div className="mb-2 flex max-h-80 flex-col gap-2 overflow-auto">
      {approvals.map((entry) => (
        <ThreadApprovalCard
          key={JSON.stringify([
            entry.thread.environmentId,
            entry.thread.threadId,
            entry.approval.requestId,
          ])}
          entry={entry}
        />
      ))}
    </div>
  );
}
