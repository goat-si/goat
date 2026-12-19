import type { ScheduledTask } from "@goat2/contracts";
import type { SafeGTFn } from "../../i18n/safeGT";

const GOAT2_PEN_CONNECTION_TAG = "Goat2PenConnectionTarget";

export interface TargetLike {
  readonly _tag?: string;
}

export interface TargetPresentationLike {
  readonly entry?: {
    readonly target?: TargetLike;
  };
}

export function isGoat2PairedPhoneTarget(target: TargetLike | null | undefined): boolean {
  return target?._tag === GOAT2_PEN_CONNECTION_TAG;
}

export function isGoat2PairedPhonePresentation(
  presentation: TargetPresentationLike | null | undefined,
): boolean {
  return isGoat2PairedPhoneTarget(presentation?.entry?.target);
}

/**
 * Creating routines on mobile requires a structurally writable transport. A paired GOAT 2 phone
 * session qualifies only when its host capability and settings write grant both allow it.
 */
export function canCreateRoutinesInTargets<Target extends TargetPresentationLike>(
  targets: ReadonlyArray<Target>,
  canUseGoat2Target: (target: Target) => boolean = () => false,
): boolean {
  return targets.some(
    (target) => !isGoat2PairedPhonePresentation(target) || canUseGoat2Target(target),
  );
}

export interface RoutineRunConfirmationCopy {
  readonly title: string;
  readonly message: string;
  readonly confirmText: string;
  readonly cancelText: string;
}

export function buildRoutineRunConfirmationCopy(input: {
  readonly routineTitle: string;
  readonly machineLabel: string;
  readonly gt: SafeGTFn;
}): RoutineRunConfirmationCopy {
  const { routineTitle, machineLabel, gt } = input;
  return {
    title: gt("Run routine on {machine}?", { machine: machineLabel }),
    message: gt("Start “{title}” now on {machine}?", {
      title: routineTitle,
      machine: machineLabel,
    }),
    confirmText: gt("Run on {machine}", { machine: machineLabel }),
    cancelText: gt("Cancel"),
  };
}

export function routineStatusLabel(task: Pick<ScheduledTask, "enabled">, gt: SafeGTFn): string {
  return task.enabled ? gt("Active") : gt("Paused");
}
