import { useAtomValue } from "@effect/atom-react";
import { useCallback, useMemo } from "react";
import type { EnvironmentId } from "@goat2/contracts";
import type { MediaGenerateImageArgs } from "@goat2/client";
import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import { sanitizeBotAvatarPath } from "@goat2/bot-face/shapes";
import { environmentPresentations } from "../../state/presentation";
import { isGoat2PenTarget } from "../settings/SettingsRouteScreen.logic";
import { fetchPenAssetToCache, PEN_HTTP_HOST } from "../../connection/penHttpTunnel";
import {
  adoptMobileMediaAsBotAvatar,
  fetchMobileMediaLibrary,
  generateMobileImage,
  uploadMobileBotAvatar,
} from "../media-gen/api";
import { useMobileMediaCapabilities } from "../media-gen/capabilitiesStore";

export interface MobileBotAvatarModelOption {
  readonly id: string;
  readonly label: string;
}

export interface MobileBotAvatarActions {
  readonly available: boolean;
  readonly aiModels: ReadonlyArray<MobileBotAvatarModelOption>;
  readonly aiLoading: boolean;
  readonly defaultAiModel: string | null;
  readonly pickAndUploadPhoto: () => Promise<
    { readonly url: string; readonly previewUri: string } | { readonly error: string } | null
  >;
  readonly generateAiPreview: (
    prompt: string,
    model: string | null,
  ) => Promise<
    { readonly mediaItemId: string; readonly previewUri: string } | { readonly error: string }
  >;
  readonly adoptAiPreview: (
    mediaItemId: string,
  ) => Promise<{ readonly url: string } | { readonly error: string }>;
  readonly resolveAvatarUrlToPreview?: (avatarUrl: string) => Promise<string | null>;
}

const ALLOWED_MIME_TYPES = new Set([
  "image/png",
  "image/jpeg",
  "image/webp",
  "image/gif",
]);

function normalizeUploadMime(raw: string | null | undefined): "image/png" | "image/jpeg" | "image/webp" | "image/gif" {
  const lower = (raw ?? "").toLowerCase().trim();
  if (lower === "image/jpg") return "image/jpeg";
  if (ALLOWED_MIME_TYPES.has(lower)) {
    return lower as "image/png" | "image/jpeg" | "image/webp" | "image/gif";
  }
  return "image/jpeg";
}

/** Hermes-safe base64 decoder (no Buffer dependency). */
function decodeBase64Bytes(base64: string): Uint8Array {
  const clean = base64.replace(/[^A-Za-z0-9+/=]/g, "");
  const table = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  let padding = 0;
  if (clean.endsWith("==")) padding = 2;
  else if (clean.endsWith("=")) padding = 1;
  const outLen = Math.max(0, Math.floor((clean.length * 3) / 4) - padding);
  const bytes = new Uint8Array(outLen);
  let outIdx = 0;
  for (let i = 0; i < clean.length; i += 4) {
    const c0 = table.indexOf(clean[i] ?? "A");
    const c1 = table.indexOf(clean[i + 1] ?? "A");
    const c2 = clean[i + 2] === "=" ? 0 : table.indexOf(clean[i + 2] ?? "A");
    const c3 = clean[i + 3] === "=" ? 0 : table.indexOf(clean[i + 3] ?? "A");
    const bits = (c0 << 18) | (c1 << 12) | (c2 << 6) | c3;
    if (outIdx < outLen) bytes[outIdx++] = (bits >> 16) & 0xff;
    if (outIdx < outLen) bytes[outIdx++] = (bits >> 8) & 0xff;
    if (outIdx < outLen) bytes[outIdx++] = bits & 0xff;
  }
  return bytes;
}

/** Loads `expo-image-picker` outside the hook body so React Compiler compiles `useMobileBotAvatarActions` cleanly. */
async function loadImagePicker() {
  return await import("expo-image-picker");
}

async function pickAndUploadAvatarPhoto(
  target: Goat2PenConnectionTarget | null,
): Promise<{ readonly url: string; readonly previewUri: string } | { readonly error: string } | null> {
  if (!target) return { error: "Host is not connected." };
  try {
    const picker = await loadImagePicker();
    const perm = await picker.requestMediaLibraryPermissionsAsync();
    if (!perm.granted) {
      return { error: "Allow photo library access in Settings to choose an image." };
    }
    const picked = await picker.launchImageLibraryAsync({
      mediaTypes: ["images"],
      allowsEditing: true,
      aspect: [1, 1],
      quality: 0.85,
      base64: true,
    });
    if (picked.canceled || !picked.assets[0]) return null;
    const asset = picked.assets[0];
    if (!asset.base64) {
      return { error: "Could not read the selected photo." };
    }
    const bytes = decodeBase64Bytes(asset.base64);
    if (bytes.byteLength === 0) {
      return { error: "Selected photo was empty." };
    }
    const mimeType = normalizeUploadMime(asset.mimeType);
    const uploaded = await uploadMobileBotAvatar(target, bytes, mimeType);
    return { url: uploaded.avatarPath, previewUri: asset.uri };
  } catch (error) {
    return {
      error: error instanceof Error ? error.message : "Could not upload image.",
    };
  }
}

async function generateAvatarAiPreview(
  target: Goat2PenConnectionTarget | null,
  prompt: string,
  model: string | null,
): Promise<{ readonly mediaItemId: string; readonly previewUri: string } | { readonly error: string }> {
  if (!target) return { error: "Host is not connected." };
  try {
    const [providerRaw, modelId] = (model ?? "").split("::");
    const provider: MediaGenerateImageArgs["provider"] =
      providerRaw === "openai" ||
      providerRaw === "google" ||
      providerRaw === "xai" ||
      providerRaw === "codex_cli" ||
      providerRaw === "antigravity_cli" ||
      providerRaw === "grok_cli" ||
      providerRaw === "local_cli" ||
      providerRaw === "auto"
        ? providerRaw
        : undefined;
    const res = await generateMobileImage(target, undefined, {
      prompt,
      aspectRatio: "1:1",
      ...(provider ? { provider } : {}),
      ...(modelId ? { model: modelId } : {}),
    });
    if (!res.libraryItemId) return { error: "Image generator returned no image." };
    const page = await fetchMobileMediaLibrary(target, { kind: "image", limit: 10 });
    const item = page.items.find((entry) => entry.id === res.libraryItemId);
    const relativePath = item?.thumbUrl ?? item?.url;
    if (!relativePath) return { error: "Generated image preview is unavailable." };
    const localUri = await fetchPenAssetToCache({
      target,
      relativeUrl: relativePath.startsWith("http")
        ? relativePath.replace(`http://${PEN_HTTP_HOST}`, "")
        : relativePath,
    });
    return { mediaItemId: res.libraryItemId, previewUri: localUri };
  } catch (error) {
    return {
      error: error instanceof Error ? error.message : "Could not generate image.",
    };
  }
}

async function adoptAvatarAiPreview(
  target: Goat2PenConnectionTarget | null,
  mediaItemId: string,
): Promise<{ readonly url: string } | { readonly error: string }> {
  if (!target) return { error: "Host is not connected." };
  try {
    const adopted = await adoptMobileMediaAsBotAvatar(target, mediaItemId);
    return { url: adopted.avatarPath };
  } catch (error) {
    return {
      error: error instanceof Error ? error.message : "Could not apply generated image.",
    };
  }
}

async function resolveAvatarPreviewUri(
  target: Goat2PenConnectionTarget | null,
  avatarUrl: string,
): Promise<string | null> {
  if (!target) return null;
  const safe = sanitizeBotAvatarPath(avatarUrl);
  if (!safe) return null;
  try {
    return await fetchPenAssetToCache({ target, relativeUrl: safe });
  } catch {
    return null;
  }
}

export function useMobileBotAvatarActions(
  environmentId: EnvironmentId | null | undefined,
): MobileBotAvatarActions | undefined {
  const presentationById = useAtomValue(environmentPresentations.presentationsAtom);
  const target: Goat2PenConnectionTarget | null = useMemo(() => {
    if (!environmentId) return null;
    const presentation = presentationById.get(environmentId);
    if (!presentation?.entry?.target || !isGoat2PenTarget(presentation)) return null;
    return presentation.entry.target as Goat2PenConnectionTarget;
  }, [environmentId, presentationById]);

  const capabilities = useMobileMediaCapabilities(target ? (environmentId ?? null) : null, target);

  const aiModels = useMemo<ReadonlyArray<MobileBotAvatarModelOption>>(() => {
    const models = (capabilities.data?.models ?? []).filter(
      (m) => m.kind === "image" && m.configured && m.operations.includes("generate_image"),
    );
    return models.map((m) => {
      const isByos =
        m.routeKind === "byos_cli" ||
        m.provider === "local_cli" ||
        m.provider === "codex_cli" ||
        m.provider === "antigravity_cli" ||
        m.provider === "grok_cli";
      const baseLabel = m.displayName || m.modelId;
      return {
        id: `${m.provider}::${m.modelId}`,
        label: isByos && !baseLabel.toLowerCase().includes("byos") ? `${baseLabel} (BYOS)` : baseLabel,
      };
    });
  }, [capabilities.data]);

  const defaultAiModel = aiModels[0]?.id ?? null;

  const pickAndUploadPhoto = useCallback(
    () => pickAndUploadAvatarPhoto(target),
    [target],
  );

  const generateAiPreview = useCallback(
    (prompt: string, model: string | null) => generateAvatarAiPreview(target, prompt, model),
    [target],
  );

  const adoptAiPreview = useCallback(
    (mediaItemId: string) => adoptAvatarAiPreview(target, mediaItemId),
    [target],
  );

  const resolveAvatarUrlToPreview = useCallback(
    (avatarUrl: string) => resolveAvatarPreviewUri(target, avatarUrl),
    [target],
  );

  if (!environmentId) return undefined;
  return {
    available: target !== null,
    aiModels,
    aiLoading: capabilities.status === "loading",
    defaultAiModel,
    pickAndUploadPhoto,
    generateAiPreview,
    adoptAiPreview,
    resolveAvatarUrlToPreview,
  };
}
