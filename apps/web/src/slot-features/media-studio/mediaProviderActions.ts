// What the Providers panel does on the host: switch a provider on or off, and keep its API key in the host's vault (never
// localStorage). Apart from the controller, so only the panel's chunk carries it.
import type { MediaModelCapability } from "@goat2/client";
import { deleteMediaProviderKeyViaApi, saveMediaProviderKeyViaApi, setMediaProviderEnabledViaApi } from "../../media-gen/api.ts";
import { applyMediaCapabilities } from "../../media-gen/capabilitiesStore.ts";
import { setMediaStudioDraft } from "../../media-gen/studio.ts";

/**
 * Keeps a route that just stopped working pinned in the draft, so resolution returns null and demands an explicit model
 * choice instead of silently switching to another (potentially paid) route.
 */
function pinLostRoute(provider: string, model: MediaModelCapability | null): void {
  if (model?.provider !== provider) return;
  setMediaStudioDraft((d) => (d.modelId === null ? { ...d, provider: model.provider, modelId: model.modelId } : d));
}

/** Toggle a media provider ON or OFF (persisted on host; updates MCP + Web + Mobile). */
export async function toggleMediaProvider(provider: string, enabled: boolean, model: MediaModelCapability | null): Promise<void> {
  applyMediaCapabilities(await setMediaProviderEnabledViaApi(provider, enabled));
  if (!enabled) pinLostRoute(provider, model);
}

/** Save or rotate a BYOK API key into the host secrets vault. */
export async function saveMediaProviderKey(provider: string, apiKey: string): Promise<void> {
  applyMediaCapabilities(await saveMediaProviderKeyViaApi(provider, apiKey));
}

/** Remove a stored BYOK API key from the host secrets vault. */
export async function deleteMediaProviderKey(provider: string, model: MediaModelCapability | null): Promise<void> {
  applyMediaCapabilities(await deleteMediaProviderKeyViaApi(provider));
  pinLostRoute(provider, model);
}
