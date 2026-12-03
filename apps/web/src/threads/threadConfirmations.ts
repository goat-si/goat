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

export function threadConfirmationPrompt(
  action: ThreadConfirmationAction,
  title: string,
): { readonly message: string; readonly variant: "default" | "destructive" } {
  const label = title.trim() || "this thread";
  switch (action) {
    case "unpin":
      return {
        message: `Unpin thread "${label}"?\nThis will move the thread out of your pinned section.`,
        variant: "default",
      };
    case "archive":
      return {
        message: `Archive thread "${label}"?`,
        variant: "default",
      };
    case "delete":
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
  const { message, variant } = threadConfirmationPrompt(input.action, input.title);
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
