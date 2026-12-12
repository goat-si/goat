import type { OnboardingChecklistStepSignal } from "@goat2/client";
import type { CuaHostStatus } from "@goat2/contracts";

/**
 * The Computer Use step from the paired computer's own status (#5643). It shows once the computer reports a platform
 * Computer Use runs on, and it is done when agents can use it there (the setting is on and the driver is ready). Hosts
 * that predate the `tools` field answer with a running driver. No status yet, or a computer that cannot run it, leaves
 * the step out.
 */
export function computerUseChecklistSignal(
  status: Pick<CuaHostStatus, "platform" | "running" | "tools"> | null,
  skipped: boolean,
): OnboardingChecklistStepSignal {
  if (status === null || status.platform === "other") return { applicable: false, completed: false };
  const completed = status.tools === "available" || (status.tools === undefined && status.running);
  return { applicable: true, completed, skipped };
}

/** The header's gap between the title column and its action, in points (the `gap-2` class). */
export const CHECKLIST_HEADER_GAP = 8;

/**
 * Whether the checklist header puts its action under the title (#5609): when the title column's text (the wider of the
 * title and the progress line, at its natural one-line width) cannot fit beside the action. All widths come from the
 * native layout, so translated labels and Android's non-linear font scaling count as they render. One row until
 * everything has been measured.
 */
export function checklistHeaderStacks(input: {
  readonly headerWidth: number;
  readonly actionWidth: number;
  readonly titleWidth: number;
}): boolean {
  if (input.headerWidth <= 0 || input.actionWidth <= 0 || input.titleWidth <= 0) return false;
  return input.headerWidth - input.actionWidth - CHECKLIST_HEADER_GAP < input.titleWidth;
}
