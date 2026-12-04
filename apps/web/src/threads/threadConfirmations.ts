// Thread sidebar action confirmation helpers (unpin, archive, delete).
// Adapted from GOAT v1 apps/web/src/hooks/useThreadActions.ts (:168-186, :952-971) and
// apps/web/src/components/Sidebar.tsx (:2307-2312) / useThreadActionMenu.ts (:339-371) (@916b5ccc1b2, MIT; docs/PROVENANCE.md).

export type ThreadConfirmationAction = "unpin" | "archive" | "delete";

export interface ThreadConfirmationSettings {
  readonly confirmThreadUnpin: boolean;
  readonly confirmThreadArchive: boolean;
  readonly confirmThreadDelete: boolean;
}

export type ConfirmDialogFn = (
  message: string,
  options?: { readonly variant?: "default" | "destructive"; readonly initialFocus?: "cancel" | "confirm" },
) => Promise<boolean>;

export function shouldConfirmThreadAction(
  action: ThreadConfirmationAction,
  settings: ThreadConfirmationSettings,
): boolean {
  switch (action) {
    case "unpin":
      return settings.confirmThreadUnpin;
    case "archive":
      return settings.confirmThreadArchive;
    case "delete":
      return settings.confirmThreadDelete;
  }
}

/** What the delete prompt knows about where the thread is deleted. */
export interface ThreadDeletePromptContext {
  /** The connected host's `host_status.softDeleteReceipts`: true keeps deleted threads 7 days, false deletes
   * permanently; null/undefined is unknown (no status yet, or a host before the field, which may have soft delete off). */
  readonly softDeleteReceipts?: boolean | null;
  /** The thread's machine when it runs on another machine (`card.machine`): that machine deletes it under its own
   * setting. Its presence decides; a blank name shows the node id. */
  readonly machine?: { readonly nodeId: string; readonly name: string } | null;
}

export function threadConfirmationPrompt(
  action: ThreadConfirmationAction,
  title: string,
  context: ThreadDeletePromptContext = {},
): { readonly message: string; readonly variant: "default" | "destructive" } {
  const label = title.trim() || "this thread";
  const machine = context.machine ? context.machine.name.trim() || context.machine.nodeId : null;
  switch (action) {
    case "unpin":
      return {
        message: `Unpin thread "${label}"?\nThis will move the thread out of your pinned section.`,
        variant: "default",
      };
    case "archive":
      return {
        message: machine ? `Archive thread "${label}" on ${machine}?` : `Archive thread "${label}"?`,
        variant: "default",
      };
    case "delete":
      // Another machine deletes under its own soft-delete setting, which this host does not know; only it can restore.
      if (machine) {
        return {
          message: `Delete thread "${label}" on ${machine}?\nIt is deleted on ${machine}. Only ${machine} can restore it, from its Recently deleted list if it keeps one.`,
          variant: "destructive",
        };
      }
      // GOAT 1 wording for a host that deletes for good (useThreadActionMenu.ts:365 @ 916b5ccc1b2).
      if (context.softDeleteReceipts === false) {
        return {
          message: `Delete thread "${label}"?\nThis permanently clears conversation history for this thread.`,
          variant: "destructive",
        };
      }
      // Recovery is promised only when the host said it keeps deleted threads: an older host (no field) or no status
      // yet may run with soft delete off and delete for good.
      if (context.softDeleteReceipts !== true) {
        return {
          message: `Delete thread "${label}"?\nIt may be deleted permanently: this host has not said whether it keeps deleted threads for 7 days.`,
          variant: "destructive",
        };
      }
      return {
        message: `Delete thread "${label}"?\nYou can restore it from Recently deleted in Settings for 7 days.`,
        variant: "destructive",
      };
  }
}

const defaultInFlightConfirmations = new Set<string>();

/**
 * Runs `onConfirmed` immediately when the corresponding confirmation setting is disabled,
 * or asks via the themed `confirmDialog` primitive first when enabled.
 * Guards against re-entrant / double-click triggers while a confirmation dialog is active or in flight.
 */
export function runWithThreadConfirmation(input: {
  readonly action: ThreadConfirmationAction;
  readonly title: string;
  readonly key?: string;
  readonly settings: ThreadConfirmationSettings;
  readonly confirm: ConfirmDialogFn;
  readonly isDialogActive?: () => boolean;
  readonly inFlight?: Set<string>;
  readonly deleteContext?: ThreadDeletePromptContext;
  readonly onConfirmed: () => void;
}): boolean {
  if (!shouldConfirmThreadAction(input.action, input.settings)) {
    input.onConfirmed();
    return true;
  }
  const lockKey = `${input.action}:${input.key ?? input.title}`;
  const inFlight = input.inFlight ?? defaultInFlightConfirmations;
  if (input.isDialogActive?.() || inFlight.has(lockKey)) {
    return false;
  }
  inFlight.add(lockKey);
  const { message, variant } = threadConfirmationPrompt(input.action, input.title, input.deleteContext);
  try {
    void Promise.resolve(
      input.confirm(message, variant === "destructive" ? { variant } : undefined),
    ).then(
      (confirmed) => {
        inFlight.delete(lockKey);
        if (confirmed) input.onConfirmed();
      },
      () => {
        inFlight.delete(lockKey);
      },
    );
  } catch {
    inFlight.delete(lockKey);
  }
  return true;
}
