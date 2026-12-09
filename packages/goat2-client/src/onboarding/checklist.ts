// Re-entrant Setup Checklist model (zero one-way doors) shared across Web and Mobile Settings.
// Every skippable onboarding-through-connection step stays discoverable, live-status-aware,
// dismissible, and re-openable. Pure, zero-dependency, Hermes-safe.

export type OnboardingChecklistStepId =
  | "account"
  | "providers"
  | "pair_machine"
  | "verify_connection"
  | "notifications"
  | "computer_use";

export type OnboardingChecklistStepStatus = "done" | "attention" | "skipped" | "pending";

export interface OnboardingChecklistStepSignal {
  readonly applicable: boolean;
  readonly completed: boolean;
  readonly skipped?: boolean | undefined;
  readonly hasError?: boolean | undefined;
}

export interface OnboardingChecklistInput {
  readonly surface: "web" | "mobile";
  readonly dismissed: boolean;
  readonly steps: Readonly<Record<OnboardingChecklistStepId, OnboardingChecklistStepSignal>>;
}

export interface OnboardingChecklistItem {
  readonly id: OnboardingChecklistStepId;
  readonly completed: boolean;
  readonly skipped: boolean;
  readonly hasError: boolean;
  readonly status: OnboardingChecklistStepStatus;
}

export interface OnboardingChecklistState {
  readonly items: ReadonlyArray<OnboardingChecklistItem>;
  readonly completedCount: number;
  readonly totalCount: number;
  readonly remainingCount: number;
  readonly allDone: boolean;
  readonly dismissed: boolean;
  readonly collapsed: boolean;
}

export interface OnboardingChecklistPrefs {
  readonly dismissed: boolean;
  readonly dismissedAtMs: number | null;
}

const WEB_STEP_ORDER: ReadonlyArray<OnboardingChecklistStepId> = [
  "account",
  "providers",
  "pair_machine",
  "verify_connection",
  "notifications",
  "computer_use",
];

const MOBILE_STEP_ORDER: ReadonlyArray<OnboardingChecklistStepId> = [
  "pair_machine",
  "verify_connection",
  "notifications",
  "account",
  "providers",
  "computer_use",
];

function statusOf(signal: OnboardingChecklistStepSignal): OnboardingChecklistStepStatus {
  if (signal.completed) return "done";
  if (signal.hasError) return "attention";
  if (signal.skipped) return "skipped";
  return "pending";
}

/** Derives ordered, applicable Setup Checklist items and completion counts from live app signals. */
export function deriveOnboardingChecklist(input: OnboardingChecklistInput): OnboardingChecklistState {
  const order = input.surface === "mobile" ? MOBILE_STEP_ORDER : WEB_STEP_ORDER;
  const items: OnboardingChecklistItem[] = [];
  for (const id of order) {
    const signal = input.steps[id];
    if (!signal.applicable) continue;
    items.push({
      id,
      completed: signal.completed,
      skipped: Boolean(signal.skipped) && !signal.completed,
      hasError: Boolean(signal.hasError) && !signal.completed,
      status: statusOf(signal),
    });
  }
  const totalCount = items.length;
  const completedCount = items.filter((item) => item.completed).length;
  const remainingCount = totalCount - completedCount;
  const allDone = totalCount > 0 && remainingCount === 0;
  return {
    items,
    completedCount,
    totalCount,
    remainingCount,
    allDone,
    dismissed: input.dismissed,
    collapsed: input.dismissed || allDone,
  };
}

/** Parses persisted checklist visibility prefs safely, returning default visible state on corrupt input. */
export function parseOnboardingChecklistPrefs(raw: string | null | undefined): OnboardingChecklistPrefs {
  if (typeof raw !== "string" || raw.length === 0 || raw.length > 512) {
    return { dismissed: false, dismissedAtMs: null };
  }
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      return { dismissed: false, dismissedAtMs: null };
    }
    const obj = parsed as Record<string, unknown>;
    const dismissed = obj["dismissed"] === true;
    const at = obj["dismissedAtMs"];
    const dismissedAtMs =
      dismissed && typeof at === "number" && Number.isFinite(at) && at > 0 ? Math.floor(at) : null;
    return { dismissed, dismissedAtMs };
  } catch {
    return { dismissed: false, dismissedAtMs: null };
  }
}

/** Serializes checklist visibility prefs cleanly. */
export function serializeOnboardingChecklistPrefs(prefs: OnboardingChecklistPrefs): string {
  return JSON.stringify({
    dismissed: prefs.dismissed,
    dismissedAtMs: prefs.dismissed ? prefs.dismissedAtMs : null,
  });
}
