import type { HostClient } from "../host/client.ts";
import type { Selection } from "../providers/defaultSelection.ts";
import { modelSelectionsEqual } from "../providers/modelTraits.ts";
import { observeFreshIdentity } from "./freshIdentitySignal.ts";
import "../i18n/groups/providerSetup.ts";
import { webT } from "../i18n/index.ts";

export type WelcomeSettings = { onboardingStartedAt?: string; onboardingCompletedAt?: string; defaultModelSelection?: Selection; mainBotModelChosenByPerson?: boolean };
export type WelcomeSettingsPatch = { onboardingStartedAt?: string; onboardingCompletedAt?: string; defaultModelSelection?: Selection | null };
export type WelcomeSettingsResult = { ok: true; value: WelcomeSettings } | { ok: false; error: string; unsupported: boolean };
const listeners = new WeakMap<HostClient, Set<(value: WelcomeSettings) => void>>();
export function watchWelcomeSettings(client: HostClient, listener: (value: WelcomeSettings) => void): () => void {
  let set = listeners.get(client);
  if (!set) { set = new Set(); listeners.set(client, set); }
  set.add(listener);
  return () => { set.delete(listener); };
}

function parse(value: unknown): WelcomeSettings | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const obj = value as Record<string, unknown>;
  const selection = obj["defaultModelSelection"];
  if (obj["mainBotModelChosenByPerson"] !== undefined && typeof obj["mainBotModelChosenByPerson"] !== "boolean") return null;
  if (obj["onboardingStartedAt"] !== undefined && typeof obj["onboardingStartedAt"] !== "string") return null;
  if (obj["onboardingCompletedAt"] !== undefined && typeof obj["onboardingCompletedAt"] !== "string") return null;
  if (selection !== undefined && selection !== null && !validSelection(selection)) return null;
  return { ...(typeof obj["onboardingStartedAt"] === "string" ? { onboardingStartedAt: obj["onboardingStartedAt"] } : {}), ...(typeof obj["onboardingCompletedAt"] === "string" ? { onboardingCompletedAt: obj["onboardingCompletedAt"] } : {}), ...(selection ? { defaultModelSelection: selection as Selection } : {}), ...(typeof obj["mainBotModelChosenByPerson"] === "boolean" ? { mainBotModelChosenByPerson: obj["mainBotModelChosenByPerson"] } : {}) };
}

function validSelection(value: unknown): value is Selection {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const obj = value as Record<string, unknown>;
  if (typeof obj["instanceId"] !== "string" || !obj["instanceId"].trim() || typeof obj["model"] !== "string" || !obj["model"].trim()) return false;
  const options = obj["options"];
  if (options == null) return true;
  if (!Array.isArray(options)) return false;
  const ids = new Set<string>();
  return options.every((option: unknown) => {
    if (!option || typeof option !== "object" || Array.isArray(option)) return false;
    const item = option as Record<string, unknown>;
    if (typeof item["id"] !== "string" || !item["id"].trim() || ids.has(item["id"]) || (typeof item["value"] !== "string" && typeof item["value"] !== "boolean")) return false;
    ids.add(item["id"]);
    return true;
  });
}

async function request(client: HostClient, patch?: WelcomeSettingsPatch): Promise<WelcomeSettingsResult> {
  // Older clients and test doubles have no client settings command: that is an unsupported host, never a throw.
  if (typeof (client as Partial<HostClient>).clientSettingsCommand !== "function") return { ok: false, error: webT("providerSetup.clientSettingsMissing"), unsupported: true };
  let result: Awaited<ReturnType<HostClient["clientSettingsCommand"]>>;
  try {
    result = await client.clientSettingsCommand(patch ? { type: "client_settings_update", patch } : { type: "client_settings_get" });
  } catch (error) {
    return { ok: false, error: error instanceof Error ? error.message : webT("providerSetup.clientSettingsMissing"), unsupported: false };
  }
  if (!result.ok) return { ok: false, error: result.error?.message ?? webT("providerSetup.clientSettingsMissing"), unsupported: result.error?.reason === "unsupported" };
  const value = parse(result.value);
  if (!value) return { ok: false, error: webT("providerSetup.clientSettingsInvalid"), unsupported: false };
  if (patch && ((patch.onboardingStartedAt !== undefined && value.onboardingStartedAt !== patch.onboardingStartedAt) || (patch.onboardingCompletedAt !== undefined && value.onboardingCompletedAt !== patch.onboardingCompletedAt) || (patch.defaultModelSelection !== undefined && (patch.defaultModelSelection === null ? value.defaultModelSelection != null : !validSelection(patch.defaultModelSelection) || !value.defaultModelSelection || !modelSelectionsEqual(value.defaultModelSelection, patch.defaultModelSelection))))) {
    return { ok: false, error: webT("providerSetup.clientSettingsNotSaved"), unsupported: false };
  }
  if (patch) for (const listener of listeners.get(client) ?? []) listener(value);
  if (patch?.onboardingStartedAt !== undefined) observeFreshIdentity(client, false);
  return { ok: true, value };
}
export const readWelcomeSettings = (client: HostClient): Promise<WelcomeSettingsResult> => request(client);
export const writeWelcomeSettings = (client: HostClient, patch: WelcomeSettingsPatch): Promise<WelcomeSettingsResult> => request(client, patch);
export const setWelcomeDefault = (client: HostClient, selection: Selection | null): Promise<WelcomeSettingsResult> => writeWelcomeSettings(client, { defaultModelSelection: selection });
