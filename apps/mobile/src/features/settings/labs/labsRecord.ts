import { useEffect, useState } from "react";

import {
  clearPart12Overrides,
  part12DefaultFlagValue,
  part12FlagValues,
  readPart12Record,
  restorePart12Flags,
  setPart12FlagOverride,
  type Part12FlagName,
  type Part12Record,
} from "../../../perf/part12Flags";
import type { LabsLift } from "./labsFeatures";

/**
 * The Part 12 record as the next launch will read it, shared by every Settings surface that shows a Labs flag (the
 * Labs page, the Storage page's conversation cache switch): a write through this module re-reads it for all of them.
 */
const listeners = new Set<() => void>();
let lifted: LabsLift = null;

function readOrNull(): Part12Record | null {
  try {
    return readPart12Record();
  } catch {
    return null;
  }
}

/**
 * The record, read on mount and again after every write made through this module; null when it cannot be read. Each
 * read lands in a new holder, so every write re-renders its readers even when the decoded record is the shared empty
 * one (the "lifted" marker the notice reads changes with it).
 */
export function useLabsRecord(): Part12Record | null {
  const [held, setHeld] = useState(() => ({ record: readOrNull() }));
  useEffect(() => {
    const listener = () => setHeld({ record: readOrNull() });
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  }, []);
  return held.record;
}

/** How Settings lifted a kill in this process (Turn back on or Reset all), if it did. */
export function labsLifted(): LabsLift {
  return lifted;
}

/** Runs a write, tells every reader to read again (a failed write may have changed nothing), and says if it worked. */
function write(change: () => boolean, onWritten?: () => void): boolean {
  let written: boolean;
  try {
    written = change();
  } catch {
    written = false;
  }
  if (written) onWritten?.();
  for (const listener of [...listeners]) listener();
  return written;
}

/**
 * Turns a Labs feature on (its experimental value) or off (its safe value) for the next launch. A choice equal to the
 * flag's default is stored as no override, so Reset all and a later default change see no stale choice.
 */
export function chooseLabsFeature(flag: Part12FlagName, on: boolean): boolean {
  const [safe, experimental] = part12FlagValues(flag);
  const value = on ? experimental : safe;
  return write(() => setPart12FlagOverride(flag, value === part12DefaultFlagValue(flag) ? null : value));
}

/** Lifts a crash-loop or manual kill; the chosen features run again from the next launch. */
export function resumeLabsFeatures(): boolean {
  return write(
    () => {
      restorePart12Flags();
      return true;
    },
    () => {
      lifted = "resume";
    },
  );
}

/** Every Labs feature back on its default from the next launch, the kill and the pending streak cleared. */
export function resetLabsFeatures(): boolean {
  return write(
    () => {
      clearPart12Overrides();
      return true;
    },
    () => {
      lifted = "reset";
    },
  );
}
