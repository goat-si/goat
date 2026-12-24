// Thread sidebar action confirmation helpers (unpin, archive, delete).
// Adapted from GOAT v1 apps/web/src/hooks/useThreadActions.ts (:168-186, :952-971) and
// apps/web/src/components/Sidebar.tsx (:2307-2312) / useThreadActionMenu.ts (:339-371) (@916b5ccc1b2, MIT; docs/PROVENANCE.md).

import { webT } from "../i18n/index.ts";
export type ThreadConfirmationAction = "unpin" | "archive" | "delete";

export interface ThreadConfirmationSettings {
  readonly confirmThreadUnpin: boolean;
  readonly confirmThreadArchive: boolean;
  readonly confirmThreadDelete: boolean;
}

export type ConfirmDialogFn = (
  message: string,
  options?: { readonly variant?: "default" | "destructive"; readonly initialFocus?: "cancel" | "confirm"; readonly labels?: { readonly confirm: string } },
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
): { readonly message: string; readonly variant: "default" | "destructive"; readonly labels?: { readonly confirm: string } } {
  const label = title.trim() || webT("thread.confirm.fallbackTitle");
  const machine = context.machine ? context.machine.name.trim() || context.machine.nodeId : null;
  switch (action) {
    case "unpin":
      return {
        message: webT("thread.confirm.unpin", { title: label }),
        variant: "default",
      };
    case "archive":
      return {
        message: machine ? webT("thread.confirm.archiveOn", { title: label, machine }) : webT("thread.confirm.archive", { title: label }),
        variant: "default",
      };
    case "delete":
      // Another machine deletes under its own soft-delete setting, which this host does not know; only it can restore.
      if (machine) {
        return {
          message: webT("thread.confirm.deleteOn", { title: label, machine }),
          variant: "destructive",
          labels: { confirm: webT("sidebar.childMenu.delete") },
        };
      }
      // GOAT 1 wording for a host that deletes for good (useThreadActionMenu.ts:365 @ 916b5ccc1b2).
      if (context.softDeleteReceipts === false) {
        return {
          message: webT("thread.confirm.deleteForever", { title: label }),
          variant: "destructive",
          labels: { confirm: webT("sidebar.childMenu.delete") },
        };
      }
      // Recovery is promised only when the host said it keeps deleted threads: an older host (no field) or no status
      // yet may run with soft delete off and delete for good.
      if (context.softDeleteReceipts !== true) {
        return {
          message: webT("thread.confirm.deleteUnknown", { title: label }),
          variant: "destructive",
          labels: { confirm: webT("sidebar.childMenu.delete") },
        };
      }
      return {
        message: webT("thread.confirm.deleteRestorable", { title: label }),
        variant: "destructive",
        labels: { confirm: webT("sidebar.childMenu.delete") },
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
  const { message, variant, labels } = threadConfirmationPrompt(input.action, input.title, input.deleteContext);
  try {
    void Promise.resolve(
      input.confirm(message, variant === "destructive" ? { variant, ...(labels ? { labels } : {}) } : undefined),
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
