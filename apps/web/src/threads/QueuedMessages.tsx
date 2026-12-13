import type { MachineRef, QueuedInput } from "@goat2/contracts-rs";
import type { ReactNode } from "react";
import { V1QueuedMessagesBanner } from "../surfaces.ts";
import type { HostClient } from "../host/client.ts";

type Command = Parameters<HostClient["command"]>[0];
type Result = Awaited<ReturnType<HostClient["command"]>>;

export function QueuedMessages(props: {
  readonly queued: readonly QueuedInput[];
  readonly threadId: string;
  readonly running: boolean;
  readonly canPromoteToSteer?: boolean | undefined;
  /** The thread's machine when it runs on another one: every queue command names it (HostClient forwards it). */
  readonly machine?: MachineRef | undefined;
  readonly run: (command: Command) => Promise<Result>;
  readonly edit: (item: QueuedInput) => void;
  readonly displayText?: ((text: string) => ReactNode) | undefined;
  readonly editingInputId?: string | null | undefined;
  readonly onCancelEdit?: (() => void) | undefined;
  readonly expanded?: boolean | undefined;
  readonly onExpandedChange?: ((expanded: boolean) => void) | undefined;
  readonly remoteLockedReason?: string | null | undefined;
  readonly queueHeld?: boolean | undefined;
  readonly queueRevision?: number | undefined;
}) {
  return <V1QueuedMessagesBanner {...props} />;
}
