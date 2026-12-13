import {
  part12DefaultFlagValue,
  part12FlagValues,
  part12FlagsExperimental,
  part12RecordFlags,
  type Part12FlagName,
  type Part12Flags,
  type Part12Launch,
  type Part12Record,
} from "../../../perf/part12Flags";

/**
 * Settings -> Labs: which Part 12 flags (perf/part12Flags.ts) a person can switch, and what the page says about each.
 * Pure, so the page and its tests read the same rules.
 */

/** What a build needs before a Labs switch can change anything. */
export type LabsRequirement = "threadFeed" | "botFeed" | "conversationCache" | "clientCore";

/** true: linked; false: not in this build; null: still being checked. */
export type LabsAvailability = Readonly<Record<LabsRequirement, boolean | null>>;

export interface LabsSwitchFeature {
  readonly flag: Part12FlagName;
  readonly requires: LabsRequirement;
}

export const LABS_NATIVE_FEEDS = [
  // ThreadFeed: threadFeedNativeGate (native/goatThreadFeedLinked: module and view).
  { flag: "mobile.feedThread", requires: "threadFeed" },
  // GoatBotScreen: goatBotNativeFeedViewAvailable (native/goatThreadFeedView: view).
  { flag: "mobile.feedBot", requires: "botFeed" },
] as const satisfies ReadonlyArray<LabsSwitchFeature>;

export const LABS_RUST_CLIENT = [
  // connection/client-core.ts + PenSocket subscription routing; GoatPenRs comes with goat-pen-rs.
  { flag: "mobile.clientCore", requires: "clientCore" },
  // connection/runtime.ts thread persistence; GoatConversationCache comes with goat-pen-rs.
  { flag: "mobile.conversationCache", requires: "conversationCache" },
] as const satisfies ReadonlyArray<LabsSwitchFeature>;

/**
 * Graduated Part 12 improvements that ship unconditionally to everyone (their legacy flags were
 * retired from part12Flags.ts), listed in Labs without a switch.
 */
export const LABS_INCLUDED = [
  "fastWorkspaceNavigation",
  "conversationPreparation",
  "botStructuralTimeline",
  "incrementalChildIndex",
] as const;

export type LabsIncludedFeature = (typeof LABS_INCLUDED)[number];

/**
 * active: on now and at the next launch. next-on: off now, on from the next launch. next-off: on now, off from the next
 * launch. off: off now and next. unavailable: this build cannot run it (the native module is not linked in this build).
 * checking: the build is still being asked.
 */
export type LabsRowStatus = "active" | "next-on" | "next-off" | "off" | "unavailable" | "checking";

export interface LabsSwitchRow {
  readonly flag: Part12FlagName;
  readonly status: LabsRowStatus;
  /** The person's stored choice, or the flag's default without one (the switch position). */
  readonly chosen: boolean;
  /** The switch can be used: the build runs the feature, the record reads and no kill holds the flags off. */
  readonly editable: boolean;
  /** Whether the row shows a switch at all. */
  readonly switchable: boolean;
}

/**
 * The next launch runs every flag on its safe value whatever was chosen: a kill is stored, or this launch ran under a
 * crash-loop kill the guard could not save (the record still holds the streak, so the next launch trips it again).
 * Turn back on (restorePart12Flags) or Reset all lifts either.
 */
export function labsChoicesHeld(record: Part12Record, launchSource: Part12Launch["source"]): boolean {
  return record.killed !== null || (launchSource === "crash-loop" && record.pendingLaunches > 0);
}

/** Settings may change a Labs choice: the record reads and nothing holds the flags off. */
export function labsChoicesEditable(record: Part12Record | null, launchSource: Part12Launch["source"]): boolean {
  return record !== null && !labsChoicesHeld(record, launchSource);
}

export function labsSwitchRow(input: {
  readonly feature: LabsSwitchFeature;
  readonly launchFlags: Part12Flags;
  readonly launchSource: Part12Launch["source"];
  readonly record: Part12Record | null;
  readonly availability: LabsAvailability;
}): LabsSwitchRow {
  const { flag, requires } = input.feature;
  const on = part12FlagValues(flag)[1];
  const available = input.availability[requires];
  const chosen =
    input.record === null ? part12DefaultFlagValue(flag) === on : part12RecordFlags(input.record)[flag] === on;
  if (available !== true) {
    return {
      flag,
      status: available === null ? "checking" : "unavailable",
      chosen,
      editable: false,
      switchable: false,
    };
  }
  const activeNow = input.launchFlags[flag] === on;
  const editable = labsChoicesEditable(input.record, input.launchSource);
  // The next launch reads the record: a held kill runs every flag on its safe value whatever was chosen.
  const nextOn = editable && chosen;
  const status: LabsRowStatus = activeNow
    ? nextOn || input.record === null
      ? "active"
      : "next-off"
    : nextOn
      ? "next-on"
      : "off";
  return { flag, status, chosen, editable, switchable: true };
}

/** How Settings lifted a kill in this process, if it did. */
export type LabsLift = "resume" | "reset" | null;

/**
 * crash-loop: the guard turned Labs off (the record holds the kill, or this launch ran safe because of it and the kill
 * could not be saved); offer Turn back on. paused: a manual kill. resumed: Turn back on worked this launch.
 * storage-read: the record cannot be read now (switches disabled). storage-launch: this launch could not read or count
 * itself, so it runs safe values.
 */
export type LabsNotice = "crash-loop" | "paused" | "resumed" | "storage-read" | "storage-launch" | null;

export function labsNotice(input: {
  readonly launchSource: Part12Launch["source"];
  readonly record: Part12Record | null;
  readonly lifted: LabsLift;
}): LabsNotice {
  if (input.record === null) return "storage-read";
  if (input.record.killed === "crash-loop") return "crash-loop";
  if (input.record.killed === "manual") return "paused";
  // After Turn back on, the note holds only while something (chosen or on by default) is still set to come back.
  if (input.lifted === "resume") return part12FlagsExperimental(part12RecordFlags(input.record)) ? "resumed" : null;
  if (input.lifted === "reset") return null;
  // The guard could not write its kill: the record is not killed, but this launch still runs safe values.
  if (input.launchSource === "crash-loop") return "crash-loop";
  if (input.launchSource === "storage-error") return "storage-launch";
  return null;
}

/** Reset all has something to undo: a stored choice or a kill. */
export function labsResettable(record: Part12Record | null): boolean {
  return record !== null && (Object.keys(record.overrides).length > 0 || record.killed !== null);
}
