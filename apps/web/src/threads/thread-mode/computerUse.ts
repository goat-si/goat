// Computer Use stop, resume and return-to-bot helpers for a thread column (split from ThreadMode.tsx).
import { localizeHostError } from "../../i18n/hostErrors";
import type { MachineRef } from "@goat2/contracts-rs";
import type { CommandResult } from "../../host/wire.ts";
import { type HostClient } from "../../host/client.ts";

type RemoteComputerUseCommand =
  | { readonly type: "stop_computer_use"; readonly reason?: string; readonly machine: MachineRef }
  | { readonly type: "resume_computer_use"; readonly machine: MachineRef };

/**
 * Stops or resumes Computer Use for either the local host (`machine` absent) or a remote
 * thread's machine (`machine` forwarded on the wire frame so remote threads never stop the
 * local gateway host).
 */
export function sendComputerUseControl(
  client: Pick<HostClient, "stopComputerUse" | "resumeComputerUse" | "command">,
  action: "stop" | "resume",
  machine?: MachineRef | null,
  reason?: string,
): Promise<CommandResult> {
  if (machine) {
    const trimmedReason = reason !== undefined && reason.trim().length > 0 ? reason : undefined;
    const frame: RemoteComputerUseCommand =
      action === "stop"
        ? {
            type: "stop_computer_use",
            ...(trimmedReason !== undefined ? { reason: trimmedReason } : {}),
            machine,
          }
        : { type: "resume_computer_use", machine };
    return (
      client as unknown as {
        command(body: RemoteComputerUseCommand): Promise<CommandResult>;
      }
    ).command(frame);
  }
  return action === "stop" ? client.stopComputerUse(reason) : client.resumeComputerUse();
}

export interface ScopedRemoteCuaStop {
  readonly scopeKey: string;
  readonly reason: string | null;
  readonly stoppedAt: number;
}

/**
 * Resolves the effective Computer Use emergency-stop state for a thread column (R4B-P1-2).
 * `HostClient.computerUseState` reflects only the local gateway host, so remote threads must never
 * inherit local emergency stops and instead track optimistic remote stops scoped to `(viewId, nodeId)`.
 */
export function resolveThreadEmergencyStopState(args: {
  readonly isRemoteThread: boolean;
  readonly scopeKey: string;
  readonly localState: {
    readonly emergencyStopped: boolean;
    readonly reason: string | null;
    readonly stoppedAt: number | null;
  };
  readonly remoteStop: ScopedRemoteCuaStop | null;
}): {
  readonly emergencyStopped: boolean;
  readonly reason: string | null;
  readonly stoppedAt: number | null;
} {
  if (!args.isRemoteThread) {
    return args.localState;
  }
  if (args.remoteStop !== null && args.remoteStop.scopeKey === args.scopeKey) {
    return {
      emergencyStopped: true,
      reason: args.remoteStop.reason,
      stoppedAt: args.remoteStop.stoppedAt,
    };
  }
  return { emergencyStopped: false, reason: null, stoppedAt: null };
}

export async function executeReturnToBotAction(args: {
  readonly cardId: string | null;
  readonly cursorThreadKey?: string | null;
  readonly resumeComputerUsePause?: (() => void | Promise<void>) | undefined;
  readonly openHandoffRequestId: string | null;
  readonly emergencyStopped: boolean;
  readonly resolveHandoff: (
    threadId: string,
    requestId: string,
  ) => Promise<{ readonly ok: boolean; readonly error?: { readonly message?: string } }>;
  readonly resumeComputerUse: () => Promise<{
    readonly ok: boolean;
    readonly error?: { readonly message?: string };
  }>;
  readonly clearThreadAgentCursor: (threadId: string) => void;
  readonly setError: (message: string | null) => void;
  readonly translate: (key: "cua.returnToBot.failed" | "cua.returnToBot.noActiveHandoff") => string;
}): Promise<void> {
  const cursorKey = args.cursorThreadKey !== undefined ? args.cursorThreadKey : args.cardId;
  if (args.resumeComputerUsePause) {
    await args.resumeComputerUsePause();
    return;
  }
  if (args.cardId && args.openHandoffRequestId) {
    const result = await args.resolveHandoff(args.cardId, args.openHandoffRequestId);
    if (result.ok && cursorKey) {
      args.clearThreadAgentCursor(cursorKey);
    }
    return;
  }
  if (args.emergencyStopped) {
    const result = await args.resumeComputerUse();
    if (result.ok && cursorKey) {
      args.clearThreadAgentCursor(cursorKey);
    } else if (!result.ok) {
      args.setError((result.error?.message ? localizeHostError(result.error.message) : null) ?? args.translate("cua.returnToBot.failed"));
    }
    return;
  }
  args.setError(args.translate("cua.returnToBot.noActiveHandoff"));
}
