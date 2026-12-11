import { useCallback, useSyncExternalStore } from "react";
import type { EnvironmentId } from "@goat2/contracts";
import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import {
  buildMediaStudioRequest, createMediaStudioStore,
  resolveMediaStudioModel,
  type MediaStudioDraft, type MediaStudioState, type MediaStudioStore,
} from "@goat2/client";
import { useEnvironments } from "../../state/environments";
import { isGoat2PenTarget } from "../settings/SettingsRouteScreen.logic";
import { deleteMobileMediaItem, deleteMobileMediaProviderKey, editMobileImage, fetchMobileMediaLibrary, generateMobileImage, generateMobileVideo, saveMobileMediaProviderKey, setMobileMediaProviderEnabled, updateMobileMediaItem, uploadMobileMediaInput } from "./api";
import { applyMobileMediaCapabilities, useMobileMediaCapabilities, type MobileMediaCapabilitiesState } from "./capabilitiesStore";
import { getMobileMediaStudioDraft, subscribeMobileMediaStudioDraft, updateMobileMediaStudioDraft } from "./events";

export interface MobileMediaStudioController {
  readonly environmentId: EnvironmentId;
  readonly state: MediaStudioState;
  readonly store: MediaStudioStore;
  readonly draft: MediaStudioDraft;
  setDraft(next: MediaStudioDraft | ((draft: MediaStudioDraft) => MediaStudioDraft)): void;
  readonly capabilities: MobileMediaCapabilitiesState;
  generate(): { readonly ok: true } | { readonly ok: false; readonly code: string };
  addReferenceBytes(bytes: Uint8Array, mimeType: string, localPreviewUri: string): Promise<boolean>;
  toggleProvider(provider: string, enabled: boolean): Promise<void>;
  saveProviderKey(provider: string, apiKey: string): Promise<void>;
  deleteProviderKey(provider: string): Promise<void>;
}

type Entry = { target: Goat2PenConnectionTarget; store: MediaStudioStore };
const entries = new Map<EnvironmentId, Entry>();

function getEntry(id: EnvironmentId, target: Goat2PenConnectionTarget): Entry {
  const existing = entries.get(id);
  if (existing) { existing.target = target; return existing; }
  const entry: Entry = {
    target,
    store: createMediaStudioStore({
      list: (query, signal) => {
        const params = new URLSearchParams(query.startsWith("?") ? query.slice(1) : query);
        const kind = params.get("kind");
        const cursor = params.get("cursor");
        const limit = params.get("limit");
        return fetchMobileMediaLibrary(entry.target, {
          ...(kind === "image" || kind === "video" ? { kind } : {}),
          ...(params.has("saved") ? { saved: params.get("saved") === "true" } : {}),
          ...(cursor ? { cursor } : {}), ...(limit ? { limit: Number(limit) } : {}),
        }, undefined, signal);
      },
      update: (itemId, args) => updateMobileMediaItem(entry.target, itemId, args),
      remove: (itemId) => deleteMobileMediaItem(entry.target, itemId),
      generate: (request, signal) => request.operation === "generate_image"
        ? generateMobileImage(entry.target, undefined, request.args, undefined, signal)
        : request.operation === "edit_image"
          ? editMobileImage(entry.target, undefined, request.args, undefined, signal)
          : generateMobileVideo(entry.target, undefined, request.args, undefined, signal),
    }, { createAbort: () => new AbortController() }),
  };
  entries.set(id, entry);
  return entry;
}

export function generateMobileStudioDraft(draft: MediaStudioDraft, capabilities: MobileMediaCapabilitiesState, store: MediaStudioStore): { readonly ok: true } | { readonly ok: false; readonly code: string } {
  const built = buildMediaStudioRequest(draft, resolveMediaStudioModel(capabilities.data, draft));
  if (!built.ok) return { ok: false, code: built.issue.code };
  store.generate(built.request, built.count);
  return { ok: true };
}

const noopSubscribe = () => () => {};
const nullSnapshot = () => null;
export function useMobileMediaStudio(environmentId: EnvironmentId): MobileMediaStudioController | null {
  const { environments } = useEnvironments();
  const environment = environments.find((item) => item.environmentId === environmentId);
  const target = environment && isGoat2PenTarget(environment) ? environment.entry.target as Goat2PenConnectionTarget : null;
  const entry = target ? getEntry(environmentId, target) : null;
  const capabilities = useMobileMediaCapabilities(target ? environmentId : null, target);
  const subscribeDraft = useCallback((listener: () => void) => subscribeMobileMediaStudioDraft(environmentId, listener), [environmentId]);
  const getDraft = useCallback(() => getMobileMediaStudioDraft(environmentId), [environmentId]);
  const draft = useSyncExternalStore(subscribeDraft, getDraft, getDraft);
  const state = useSyncExternalStore(entry?.store.subscribe ?? noopSubscribe, entry?.store.getState ?? nullSnapshot, entry?.store.getState ?? nullSnapshot);
  if (!entry || !draft || !state) return null;
  return {
    environmentId, state, store: entry.store, draft, capabilities,
    setDraft: (next) => updateMobileMediaStudioDraft(environmentId, (current) => typeof next === "function" ? next(current) : next),
    generate: () => generateMobileStudioDraft(getMobileMediaStudioDraft(environmentId), capabilities, entry.store),
    async addReferenceBytes(bytes, mimeType, localPreviewUri) {
      if (mimeType !== "image/png" && mimeType !== "image/jpeg" && mimeType !== "image/webp" && mimeType !== "image/gif") return false;
      try {
        const uploaded = await uploadMobileMediaInput(entry.target, bytes, mimeType);
        updateMobileMediaStudioDraft(environmentId, (current) => ({ ...current, references: [...current.references, { path: uploaded.path, previewUrl: localPreviewUri }] }));
        return true;
      } catch { return false; }
    },
    async toggleProvider(provider, enabled) {
      const activeBefore = resolveMediaStudioModel(capabilities.data, getMobileMediaStudioDraft(environmentId));
      const updated = await setMobileMediaProviderEnabled(entry.target, provider, enabled);
      applyMobileMediaCapabilities(environmentId, updated);
      if (!enabled && activeBefore?.provider === provider) {
        // Keep the disabled route pinned so resolution returns null and demands an explicit choice
        // instead of silently switching to another (potentially paid) provider.
        updateMobileMediaStudioDraft(environmentId, (current) =>
          current.modelId === null
            ? { ...current, provider: activeBefore.provider, modelId: activeBefore.modelId }
            : current,
        );
      }
    },
    async saveProviderKey(provider, apiKey) {
      const updated = await saveMobileMediaProviderKey(entry.target, provider, apiKey);
      applyMobileMediaCapabilities(environmentId, updated);
    },
    async deleteProviderKey(provider) {
      const activeBefore = resolveMediaStudioModel(capabilities.data, getMobileMediaStudioDraft(environmentId));
      const updated = await deleteMobileMediaProviderKey(entry.target, provider);
      applyMobileMediaCapabilities(environmentId, updated);
      if (activeBefore?.provider === provider) {
        updateMobileMediaStudioDraft(environmentId, (current) =>
          current.modelId === null
            ? { ...current, provider: activeBefore.provider, modelId: activeBefore.modelId }
            : current,
        );
      }
    },
  };
}
