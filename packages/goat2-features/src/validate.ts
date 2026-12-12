// Validates a manifest object as scripts/generate-feature-index.ts imports it: the types say the same, but a manifest
// is also read by tools, so every rule a type cannot express (integers, unique entries, a known slot, the grammar of
// `when`) is checked here, once, for the codegen and the tests.
import { FEATURE_SURFACES, isSlotId, type SlotId } from "./manifest.ts";
import { parseWhen } from "./when.ts";

export interface ManifestValidationOptions {
  /** The manifest's folder name: the id must be `goat.<folder>`. */
  readonly folder?: string;
  /** Slots some shell file hosts; a registration elsewhere would never render. */
  readonly hostedSlots?: ReadonlySet<SlotId>;
}

const FEATURE_NAME = /^[a-z][a-z0-9-]*$/;
const CAPABILITY = /^[A-Za-z][A-Za-z0-9]*$/;
const SCENARIO = /^[a-z0-9][a-z0-9._-]*$/;
const MANIFEST_KEYS = new Set(["id", "manifestVersion", "requires", "surfaces", "slots", "load", "budget"]);
const BUDGET_KEYS = new Set(["entryBytes", "chunkGzipMax", "idleTimers", "wireScenarios"]);

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isCount(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function uniqueNames(value: unknown, pattern: RegExp, what: string, problems: string[]): void {
  if (!Array.isArray(value)) {
    problems.push(what + " must be an array");
    return;
  }
  const seen = new Set<unknown>();
  for (const item of value) {
    if (typeof item !== "string" || !pattern.test(item)) problems.push(what + " has an invalid entry " + JSON.stringify(item));
    else if (seen.has(item)) problems.push(what + " lists " + item + " twice");
    seen.add(item);
  }
}

/** Every problem with `value` as a feature manifest; empty when it is valid. */
export function validateFeatureManifest(value: unknown, options: ManifestValidationOptions = {}): string[] {
  const problems: string[] = [];
  if (!isRecord(value)) return ["the manifest is not an object"];
  for (const key of Object.keys(value)) if (!MANIFEST_KEYS.has(key)) problems.push("unknown field " + key);

  const id = value["id"];
  if (typeof id !== "string" || !id.startsWith("goat.") || !FEATURE_NAME.test(id.slice("goat.".length))) {
    problems.push("id must be goat.<name> with a lowercase name, got " + JSON.stringify(id));
  } else if (options.folder !== undefined && id !== "goat." + options.folder) {
    problems.push("id " + id + " must be goat." + options.folder + ", after its folder");
  }
  if (value["manifestVersion"] !== 1) problems.push("manifestVersion must be 1");

  const requires = value["requires"];
  if (!isRecord(requires)) problems.push("requires must be an object");
  else {
    uniqueNames(requires["hostCapabilities"], CAPABILITY, "requires.hostCapabilities", problems);
    if (!isCount(requires["contractsMin"])) problems.push("requires.contractsMin must be a whole number >= 0");
    for (const key of Object.keys(requires)) if (key !== "hostCapabilities" && key !== "contractsMin") problems.push("unknown field requires." + key);
  }

  const surfaces = value["surfaces"];
  if (!isRecord(surfaces)) problems.push("surfaces must be an object");
  else {
    for (const [key, on] of Object.entries(surfaces)) {
      if (!(FEATURE_SURFACES as readonly string[]).includes(key)) problems.push("unknown surface " + key);
      else if (on !== true) problems.push("surfaces." + key + " must be true or absent");
    }
    if (!FEATURE_SURFACES.some((surface) => surfaces[surface] === true)) problems.push("surfaces must name at least one surface");
  }

  const slots = value["slots"];
  if (!Array.isArray(slots) || slots.length === 0) problems.push("slots must list at least one registration");
  else {
    const seen = new Set<string>();
    for (const [index, registration] of slots.entries()) {
      const at = "slots[" + index + "]";
      if (!isRecord(registration)) {
        problems.push(at + " is not an object");
        continue;
      }
      for (const key of Object.keys(registration)) if (key !== "slot" && key !== "order" && key !== "when") problems.push("unknown field " + at + "." + key);
      const slot = registration["slot"];
      if (!isSlotId(slot)) problems.push(at + ".slot " + JSON.stringify(slot) + " is not a slot id");
      else if (options.hostedSlots && !options.hostedSlots.has(slot)) problems.push(at + ".slot " + slot + " has no host in the app shell yet");
      const order = registration["order"];
      if (order !== undefined && !(typeof order === "number" && Number.isSafeInteger(order))) problems.push(at + ".order must be a whole number");
      const when = registration["when"];
      if (when !== undefined && (typeof when !== "string" || parseWhen(when) === null)) {
        problems.push(at + ".when " + JSON.stringify(when) + " is not key, !key or key=value");
      }
      const key = String(slot) + " " + String(when ?? "");
      if (seen.has(key)) problems.push(at + " repeats a registration for " + String(slot));
      seen.add(key);
    }
  }

  if (typeof value["load"] !== "function") problems.push("load must be a function");

  const budget = value["budget"];
  if (!isRecord(budget)) problems.push("budget must be an object");
  else {
    for (const key of Object.keys(budget)) if (!BUDGET_KEYS.has(key)) problems.push("unknown field budget." + key);
    if (budget["entryBytes"] !== 0) problems.push("budget.entryBytes must be 0");
    if (budget["idleTimers"] !== 0) problems.push("budget.idleTimers must be 0");
    const chunk = budget["chunkGzipMax"];
    if (!isCount(chunk) || chunk === 0) problems.push("budget.chunkGzipMax must be a whole number > 0");
    if (budget["wireScenarios"] !== undefined) uniqueNames(budget["wireScenarios"], SCENARIO, "budget.wireScenarios", problems);
  }
  return problems;
}
