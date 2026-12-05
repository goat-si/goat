// What a new thread or bot runs, and whether it may start (split out of ModelChip.tsx, which renders the picker):
// the selection type, the built-in default, the first usable provider model, and the send-time start check.
import englishCatalog from "../i18n/translations/en.json";
import { webT } from "../i18n/index.ts";
import { title } from "./view.ts";
import type { ServerProviderEntry, ServerProviderModel } from "./wire.ts";

export interface Selection { instanceId: string; model: string; options?: Array<{ id: string; value: string | boolean }> | null }

/** What a thread without a card runs until the person picks (the GOAT 2 default since Part 1). */
export const DEFAULT_SELECTION: Selection = { instanceId: "codex", model: "gpt-6.1-sol" };

/** A provider's catalog model by slug, else by alias. */
export function findCatalogModel(
  models: ReadonlyArray<ServerProviderModel> | undefined,
  modelId: string,
): ServerProviderModel | undefined {
  if (!models) return undefined;
  return models.find((m) => m.slug === modelId) ?? models.find((m) => m.aliases?.includes(modelId));
}

/**
 * What a new thread or bot runs until the person picks: the first enabled ready provider's catalog default (else its
 * first model), falling back to the first enabled provider that reports models in catalog order. While the provider
 * list has not arrived (null) the built-in default stands in; once it has arrived and no enabled provider reports a
 * model, there is nothing to run: null, and callers refuse to create (noModelReason).
 */
export function defaultSelection(entries: ReadonlyArray<ServerProviderEntry> | null | undefined): Selection | null {
  if (entries == null) return DEFAULT_SELECTION;
  const usable = entries.filter((e) => e.enabled && e.probe.models.length > 0);
  const entry = usable.find((e) => e.probe.status === "ready") ?? usable[0];
  if (!entry) return null;
  const model = entry.probe.models.find((m) => m.isDefault) ?? entry.probe.models[0];
  if (!model) return null;
  return { instanceId: entry.instanceId, model: model.slug };
}

/** Why a new thread or bot cannot start when defaultSelection found nothing to run: the English source sentence.
 *  startableSelection returns it in the language shown when it is called. */
export const noModelReason: string = englishCatalog["providers.modelChip.noModel"];

/** Why a new thread or bot cannot start yet while the provider list has not arrived (connected host with a list); English
 *  source, translated by startableSelection. */
export const modelsLoadingReason: string = englishCatalog["providers.modelChip.loading"];

/**
 * Whether a new thread or bot may start on this selection, checked when it is sent (round-2 review of gap G14). A pick
 * or a project's default model must still be listed by an enabled provider (a provider may have been turned off or its
 * catalog changed since the pick); with no selection there is nothing to run (noModelReason). While the provider list
 * has not arrived the built-in default is only a placeholder, so nothing starts (modelsLoadingReason); a host that
 * refused the provider list (no providers module) has no list to check against, and the host decides.
 */
export function startableSelection(selection: Selection | null, entries: ReadonlyArray<ServerProviderEntry> | null,
  providersRefused: string | null): { ok: true; selection: Selection } | { ok: false; reason: string } {
  if (entries === null) return providersRefused !== null && selection ? { ok: true, selection } : { ok: false, reason: webT("providers.modelChip.loading") };
  if (!selection) return { ok: false, reason: webT("providers.modelChip.noModel") };
  const entry = entries.find((e) => e.instanceId === selection.instanceId);
  if (!entry || !entry.enabled || !findCatalogModel(entry.probe.models, selection.model)) {
    return { ok: false, reason: entry ? webT("providers.modelChip.unavailableFrom", { model: selection.model, provider: title(entry) }) : webT("providers.modelChip.unavailable", { model: selection.model }) };
  }
  return { ok: true, selection };
}
