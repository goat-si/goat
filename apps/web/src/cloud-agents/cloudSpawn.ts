// The start request from what a person chose and what the provider offers now. Models, machines, systems and efforts are the
// host's own strings.
import type { CloudAgentCapabilities, CloudAgentRepoTarget, CloudAgentSpawnRequest, CloudAgentVmPreset } from "@goat2/contracts-rs";
import type { CloudTarget } from "./cloudTargets.ts";

export interface CloudChoices {
  readonly model: string | null;
  readonly effort: string | null;
  readonly vmPreset: string | null;
  readonly operatingSystem: string | null;
  /** US dollars as typed. */
  readonly limit: string;
}
export const NO_CHOICES: CloudChoices = { model: null, effort: null, vmPreset: null, operatingSystem: null, limit: "" };

/** cloud_agent.rs CLOUD_AGENT_MAX_PROMPT and the title's length, both in characters. */
export const CLOUD_PROMPT_MAX = 100_000;
const TITLE_MAX = 200;
const MAX_CENTS = 4_294_967_295;

/** Dollars to cents. null: nothing typed. "invalid": not an amount above zero with at most two decimals. */
export function limitCents(typed: string): number | null | "invalid" {
  const text = typed.trim().replace(/^\$/, "").replace(",", ".");
  if (text === "") return null;
  if (!/^\d{1,8}(\.\d{1,2})?$/.test(text)) return "invalid";
  const cents = Math.round(Number(text) * 100);
  return cents >= 1 && cents <= MAX_CENTS ? cents : "invalid";
}

/** A person set a limit that would not reach the provider. Then nothing may start: it could cost more than they allowed. */
export const limitLost = (choices: CloudChoices, can: CloudAgentCapabilities | null): boolean => choices.limit.trim() !== "" && can?.spendingLimit !== true;

const listed = (value: string | null, options: ReadonlyArray<string>) => (value !== null && options.includes(value) ? value : null);

/** The choices the provider still offers. A stale one falls back to the provider's own default. */
export function currentChoices(choices: CloudChoices, can: CloudAgentCapabilities | null): CloudChoices {
  if (!can) return NO_CHOICES;
  const model = listed(choices.model, can.models.map((entry) => entry.id));
  return {
    model,
    effort: listed(choices.effort, can.models.find((entry) => entry.id === model)?.efforts ?? []),
    vmPreset: listed(choices.vmPreset, can.vmPresets.map((preset) => preset.id)),
    operatingSystem: listed(choices.operatingSystem, can.operatingSystems),
    limit: can.spendingLimit ? choices.limit : "",
  };
}

/** The chosen model or effort is no longer offered. Without a word the start would run, and cost, on the provider's default. */
export function choiceGone(choices: CloudChoices, can: CloudAgentCapabilities | null): boolean {
  const now = currentChoices(choices, can);
  return now.model !== choices.model || now.effort !== choices.effort;
}

const SYSTEMS: Readonly<Record<string, string>> = { linux: "Linux", macos: "macOS", windows: "Windows" };
export const systemLabel = (id: string): string => (Object.hasOwn(SYSTEMS, id) ? SYSTEMS[id] ?? id : id);

/** "4 vCPU · 16 GB · 100 GB disk · A100", from what the provider said. */
export function presetFacts(preset: CloudAgentVmPreset, disk: (gb: number) => string): string {
  return [
    preset.cpus === undefined ? null : preset.cpus + " vCPU",
    preset.memoryGb === undefined ? null : preset.memoryGb + " GB",
    preset.diskGb === undefined ? null : disk(preset.diskGb),
    preset.gpu ?? null,
  ].filter((part) => part !== null).join(" · ");
}

export function spawnInput(input: {
  readonly target: CloudTarget; readonly prompt: string; readonly repos: ReadonlyArray<CloudAgentRepoTarget>;
  readonly choices: CloudChoices; readonly capabilities: CloudAgentCapabilities | null;
}): CloudAgentSpawnRequest {
  const chosen = currentChoices(input.choices, input.capabilities);
  const cents = limitCents(chosen.limit);
  const title = [...(input.prompt.trim().split("\n")[0] ?? "")].slice(0, TITLE_MAX).join("").trim();
  return {
    providerId: input.target.providerId,
    // Always named: an account the person did not see is never charged.
    providerInstanceId: input.target.providerInstanceId,
    prompt: input.prompt,
    repos: [...input.repos],
    ...(title ? { title } : {}),
    ...(chosen.model ? { model: chosen.model } : {}),
    ...(chosen.effort ? { effort: chosen.effort } : {}),
    ...(chosen.vmPreset ? { vmPreset: chosen.vmPreset } : {}),
    ...(chosen.operatingSystem ? { operatingSystem: chosen.operatingSystem } : {}),
    ...(typeof cents === "number" ? { maxCostCents: cents } : {}),
  };
}
