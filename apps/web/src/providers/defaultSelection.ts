import { englishWebText, webT } from "../i18n/index.ts";
import { providerState, title } from "./view.ts";
import type { ServerProviderEntry, ServerProviderModel } from "./wire.ts";

/** Why the host refuses new work that names an account (account_start.rs check_named_account). A limit is no such reason. */
export const REFUSED_BY_NAME: ReadonlySet<string> = new Set(["paused", "needs_reauth", "account_deactivated", "org_disabled"]);

export function isStartableProviderEntry(entry: ServerProviderEntry): boolean {
  if (!entry.enabled || !entry.probe.installed) return false;
  if (entry.probe.status === "disabled" || entry.probe.status === "error") return false;
  if (REFUSED_BY_NAME.has(entry.accountHealth?.closedReason ?? "")) return false;
  const st = providerState(entry);
  return st.busy === null && st.need !== "sign-in" && st.need !== "install" && st.need !== "repair";
}

export interface Selection { instanceId: string; model: string; options?: Array<{ id: string; value: string | boolean }> | null }

/** Legacy fallback retained for existing consumers that already have a running thread. */
export const DEFAULT_SELECTION: Selection = { instanceId: "codex", model: "gpt-6.1-sol" };

export function findCatalogModel(
  models: ReadonlyArray<ServerProviderModel> | undefined,
  modelId: string,
): ServerProviderModel | undefined {
  if (!models) return undefined;
  return models.find((m) => m.slug === modelId) ?? models.find((m) => m.aliases?.includes(modelId));
}

/** A catalog alone is not a user's model choice. */
export function defaultSelection(_entries: ReadonlyArray<ServerProviderEntry> | null | undefined): Selection | null {
  return null;
}

/** Why a new thread or bot cannot start when defaultSelection found nothing to run: the English source sentence.
 *  startableSelection returns it in the language shown when it is called. */
export const noModelReason: string = englishWebText("welcome.defaults.chooseModelFirst");

/** Why a new thread or bot cannot start yet while the provider list has not arrived (connected host with a list); English
 *  source, translated by startableSelection. */
export const modelsLoadingReason: string = englishWebText("providers.modelChip.loading");

/** Recheck saved and explicit picks at send time because models and providers can change.
 * Wait for the list unless the host refused it, in which case the host validates the selection. */
export function startableSelection(selection: Selection | null, entries: ReadonlyArray<ServerProviderEntry> | null,
  providersRefused: string | null): { ok: true; selection: Selection } | { ok: false; reason: string } {
  if (entries === null) return providersRefused !== null && selection ? { ok: true, selection } : { ok: false, reason: webT("providers.modelChip.loading") };
  if (!selection) return { ok: false, reason: webT("welcome.defaults.chooseModelFirst") };
  const entry = entries.find((e) => e.instanceId === selection.instanceId);
  if (!entry || !isStartableProviderEntry(entry) || !findCatalogModel(entry.probe.models, selection.model)) {
    return { ok: false, reason: entry ? webT("providers.modelChip.unavailableFrom", { model: selection.model, provider: title(entry) }) : webT("providers.modelChip.unavailable", { model: selection.model }) };
  }
  return { ok: true, selection };
}
