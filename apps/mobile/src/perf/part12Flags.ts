import { AppState, Platform } from "react-native";

import { defaultHotShellKvStore } from "../persistence/hot-shell-store";

/**
 * PRD Part 12 mobile flags. The first value of each flag is its safe value: the path the app shipped before Part 12.
 * The kill switch, the crash-loop guard and a storage error run every flag on its safe value. Without an override a
 * flag runs its default (PART12_DEFAULT_FLAGS); Part 12 Cut R4 turned all four on by default, and a build without
 * the native module still runs the safe path (each call site checks that the module is linked).
 * Flags are read once per launch and frozen for the process, so a rendering path never flips mid-session; changes
 * apply at the next launch.
 */
const PART12_FLAG_VALUES = {
  "mobile.clientCore": ["rn", "rust"],
  "mobile.feedThread": ["rn", "native"],
  "mobile.feedBot": ["rn", "native"],
  "mobile.conversationCache": ["off", "on"],
} as const satisfies Record<string, readonly [string, ...Array<string>]>;

export type Part12FlagName = keyof typeof PART12_FLAG_VALUES;
export type Part12FlagValue<Name extends Part12FlagName> = (typeof PART12_FLAG_VALUES)[Name][number];
export type Part12Flags = { readonly [Name in Part12FlagName]: Part12FlagValue<Name> };

/** Part 12 Cut R4: what a launch with no override runs. */
const PART12_DEFAULT_FLAGS: Part12Flags = {
  "mobile.clientCore": "rust",
  "mobile.feedThread": "native",
  "mobile.feedBot": "native",
  "mobile.conversationCache": "on",
};

/** One record in the synchronous hot-shell KV store (SQLite on device), read once at launch. */
const RECORD_KEY = "goat.mobile.part12.v1";
/** This many launches in a row that never proved healthy put every flag back on its safe value. */
const CRASH_LOOP_LIMIT = 2;
/** Foreground time after which a launch counts as healthy (reaching the background normally also counts). */
const HEALTHY_AFTER_MS = 10_000;
const LAUNCH_GLOBAL = "__GOAT_PART12_LAUNCH__";

export type Part12Kill = "manual" | "crash-loop";

export interface Part12Record {
  readonly overrides: Readonly<Partial<Record<Part12FlagName, string>>>;
  readonly killed: Part12Kill | null;
  /** Launches with a non-safe flag that started and have not yet proved healthy. */
  readonly pendingLaunches: number;
  /** Turn perf tracing on at launch (release-device qualification runs). */
  readonly trace: boolean;
}

export interface Part12Kv {
  readonly getStringSync: (key: string) => string | null;
  readonly setStringSync: (key: string, value: string) => void;
}

/** How a launch tells the crash-loop guard about itself. Null disables the guard (dev builds reload constantly). */
export interface Part12LaunchGuard {
  /** False for a background launch (silent push, background fetch): it never counts toward a crash loop. */
  readonly foreground: boolean;
  /** Calls back once, when the launch has proved healthy. */
  readonly whenHealthy: (callback: () => void) => void;
}

export interface Part12Launch {
  readonly flags: Part12Flags;
  /**
   * defaults: every flag on its default; overrides: at least one flag off its default; manual / crash-loop: killed;
   * storage-error: the record could not be read, or this launch could not be counted, so every flag runs safe.
   */
  readonly source: "defaults" | "overrides" | Part12Kill | "storage-error";
  readonly trace: boolean;
}

const EMPTY_RECORD: Part12Record = { overrides: {}, killed: null, pendingLaunches: 0, trace: false };

function flagNames(): Array<Part12FlagName> {
  return Object.keys(PART12_FLAG_VALUES) as Array<Part12FlagName>;
}

function isFlagName(name: string): name is Part12FlagName {
  return Object.hasOwn(PART12_FLAG_VALUES, name);
}

function isFlagValue(name: Part12FlagName, value: unknown): boolean {
  return typeof value === "string" && (PART12_FLAG_VALUES[name] as ReadonlyArray<string>).includes(value);
}

function safeFlags(): Part12Flags {
  return Object.fromEntries(flagNames().map((name) => [name, PART12_FLAG_VALUES[name][0]])) as Part12Flags;
}

/** A flag's value when no override is stored (Part 12 Cut R4 defaults). */
export function part12DefaultFlagValue<Name extends Part12FlagName>(name: Name): Part12FlagValue<Name> {
  return PART12_DEFAULT_FLAGS[name];
}

/** The flags a record asks for, kills aside: each override on top of the defaults. */
export function part12RecordFlags(record: Part12Record): Part12Flags {
  const flags: Record<string, string> = { ...PART12_DEFAULT_FLAGS };
  for (const name of flagNames()) {
    const value = record.overrides[name];
    if (value !== undefined) flags[name] = value;
  }
  return flags as Part12Flags;
}

/** Whether any flag differs from its safe value: such a launch counts toward the crash-loop guard. */
export function part12FlagsExperimental(flags: Part12Flags): boolean {
  const safe = safeFlags();
  return flagNames().some((name) => flags[name] !== safe[name]);
}

/** A flag's values, safe value first (Settings -> Labs offers the safe value and the experimental one). */
export function part12FlagValues<Name extends Part12FlagName>(name: Name): (typeof PART12_FLAG_VALUES)[Name] {
  return PART12_FLAG_VALUES[name];
}

/** Anything unreadable decodes to the safe record: corrupt JSON, unknown flags and unknown values are dropped. */
function decodeRecord(raw: string | null): Part12Record {
  if (raw === null) return EMPTY_RECORD;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return EMPTY_RECORD;
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return EMPTY_RECORD;
  const fields = parsed as Record<string, unknown>;
  const overrides: Partial<Record<Part12FlagName, string>> = {};
  if (typeof fields.overrides === "object" && fields.overrides !== null) {
    for (const [name, value] of Object.entries(fields.overrides)) {
      if (isFlagName(name) && isFlagValue(name, value) && typeof value === "string") overrides[name] = value;
    }
  }
  const pending = fields.pendingLaunches;
  return {
    overrides,
    killed: fields.killed === "manual" || fields.killed === "crash-loop" ? fields.killed : null,
    pendingLaunches: typeof pending === "number" && Number.isInteger(pending) && pending > 0 ? pending : 0,
    trace: fields.trace === true,
  };
}

function writeRecord(kv: Part12Kv, record: Part12Record): void {
  kv.setStringSync(RECORD_KEY, JSON.stringify(record));
}

/** The record as it stands now: what the next launch will read. */
export function readPart12Record(kv: Part12Kv = defaultHotShellKvStore): Part12Record {
  return decodeRecord(kv.getStringSync(RECORD_KEY));
}

/**
 * Reads the record once and resolves this launch's flags. A launch running any non-safe flag counts as pending
 * until it proves healthy; when CRASH_LOOP_LIMIT launches in a row never did, this launch writes a crash-loop kill
 * (clearing the streak in the same write) and runs every flag on its safe value.
 */
export function loadPart12Launch(kv: Part12Kv, guard: Part12LaunchGuard | null): Part12Launch {
  let record: Part12Record;
  try {
    record = readPart12Record(kv);
  } catch {
    return { flags: safeFlags(), source: "storage-error", trace: false };
  }
  if (record.killed !== null) return { flags: safeFlags(), source: record.killed, trace: record.trace };
  if (guard !== null && record.pendingLaunches >= CRASH_LOOP_LIMIT) {
    // Safe values either way; when the write fails the next launch takes this path again.
    tryWriteRecord(kv, { ...record, killed: "crash-loop", pendingLaunches: 0 });
    return { flags: safeFlags(), source: "crash-loop", trace: record.trace };
  }
  const resolved = part12RecordFlags(record);
  const experimental = part12FlagsExperimental(resolved);
  const onDefaults = flagNames().every((name) => resolved[name] === PART12_DEFAULT_FLAGS[name]);
  if (guard !== null && guard.foreground && !experimental && record.pendingLaunches > 0) {
    // A foreground launch on safe values ends any streak: an old crash must not pair with a later one.
    tryWriteRecord(kv, { ...record, pendingLaunches: 0 });
  }
  if (experimental && guard !== null && guard.foreground) {
    // An uncounted launch would be invisible to the crash-loop guard, so it runs safe values instead.
    if (!tryWriteRecord(kv, { ...record, pendingLaunches: record.pendingLaunches + 1 })) {
      return { flags: safeFlags(), source: "storage-error", trace: record.trace };
    }
    guard.whenHealthy(() => {
      // Runs from a timer or an AppState event, where a throw would be fatal. If the write fails the next launch
      // sees this one as pending; at worst a later launch reverts to safe values.
      try {
        // Re-read: a flag change made during this launch must survive the acknowledgement.
        writeRecord(kv, { ...readPart12Record(kv), pendingLaunches: 0 });
      } catch {
        return;
      }
    });
  }
  return { flags: resolved, source: onDefaults ? "defaults" : "overrides", trace: record.trace };
}

function tryWriteRecord(kv: Part12Kv, record: Part12Record): boolean {
  try {
    writeRecord(kv, record);
    return true;
  } catch {
    return false;
  }
}

/**
 * Release builds. A launch counts unless it is a real iOS background launch (Android reports "background" until
 * the activity resumes, so every Android launch counts). It is healthy after HEALTHY_AFTER_MS, or once the app has
 * been active and then leaves that state (app switcher, background, a system alert): a crash produces no AppState
 * event, so any such transition proves the launch ran.
 */
function appLaunchGuard(): Part12LaunchGuard | null {
  if (typeof __DEV__ !== "undefined" && __DEV__) return null;
  return {
    foreground: Platform.OS !== "ios" || AppState.currentState !== "background",
    whenHealthy: (callback) => {
      let done = false;
      let wasActive = AppState.currentState === "active";
      const finish = () => {
        if (done) return;
        done = true;
        clearTimeout(timer);
        subscription.remove();
        callback();
      };
      const subscription = AppState.addEventListener("change", (state) => {
        if (state === "active") wasActive = true;
        else if (wasActive || state === "background") finish();
      });
      const timer = setTimeout(finish, HEALTHY_AFTER_MS);
    },
  };
}

/**
 * This process's launch, resolved on first use and kept on globalThis so a module re-run (fast refresh) neither
 * re-reads the record nor counts a second launch.
 */
export function part12Launch(): Part12Launch {
  const holder = globalThis as { [LAUNCH_GLOBAL]?: Part12Launch };
  const existing = holder[LAUNCH_GLOBAL];
  if (existing !== undefined) return existing;
  const launch = loadPart12Launch(defaultHotShellKvStore, appLaunchGuard());
  holder[LAUNCH_GLOBAL] = launch;
  return launch;
}

/** The Part 12 flags this process runs with. */
export function part12Flags(): Part12Flags {
  return part12Launch().flags;
}

/** Sets (or with null clears) a flag for the next launch. Returns false for an unknown flag or value. */
export function setPart12FlagOverride(name: string, value: string | null, kv: Part12Kv = defaultHotShellKvStore): boolean {
  if (!isFlagName(name) || (value !== null && !isFlagValue(name, value))) return false;
  const record = readPart12Record(kv);
  const overrides: Partial<Record<Part12FlagName, string>> = { ...record.overrides };
  if (value === null) delete overrides[name];
  else overrides[name] = value;
  writeRecord(kv, { ...record, overrides });
  return true;
}

/** Kill switch: from the next launch every flag runs on its safe value until restorePart12Flags. */
export function killPart12Flags(kv: Part12Kv = defaultHotShellKvStore): void {
  writeRecord(kv, { ...readPart12Record(kv), killed: "manual", pendingLaunches: 0 });
}

/** Lifts a manual or crash-loop kill and clears the pending streak; overrides apply again from the next launch. */
export function restorePart12Flags(kv: Part12Kv = defaultHotShellKvStore): void {
  writeRecord(kv, { ...readPart12Record(kv), killed: null, pendingLaunches: 0 });
}

/**
 * Settings -> Labs "Reset all": every flag back on its default from the next launch. Clears the overrides, any kill
 * and the pending streak; keeps the trace switch, which is not a Labs feature.
 */
export function clearPart12Overrides(kv: Part12Kv = defaultHotShellKvStore): void {
  writeRecord(kv, { ...readPart12Record(kv), overrides: {}, killed: null, pendingLaunches: 0 });
}

/** Whether perf tracing turns itself on at the next launch. */
export function setPart12TraceAtLaunch(enabled: boolean, kv: Part12Kv = defaultHotShellKvStore): void {
  writeRecord(kv, { ...readPart12Record(kv), trace: enabled });
}
