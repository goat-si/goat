import type { MediaModelCapability, MediaOutputSize } from "@goat2/contracts-rs";
import type { MediaStudioDraft, MediaStudioMode } from "./mediaStudioDraft.ts";

function listOf<T>(value: ReadonlyArray<T> | null | undefined): ReadonlyArray<T> {
  return Array.isArray(value) ? value : [];
}

export function mediaModelOutputSizes(model: MediaModelCapability | null | undefined): ReadonlyArray<MediaOutputSize> {
  return listOf(model?.outputSizes);
}

export function mediaModelQualities(model: MediaModelCapability | null | undefined): ReadonlyArray<string> {
  return listOf(model?.qualities);
}

export function mediaModelOutputFormats(model: MediaModelCapability | null | undefined): ReadonlyArray<string> {
  return listOf(model?.outputFormats);
}

const PIXEL_SIZE = /^\s*(\d+)\s*[x×]\s*(\d+)\s*$/i;

export function isMediaPixelSize(value: string | null | undefined): boolean {
  return typeof value === "string" && PIXEL_SIZE.test(value);
}

function parsePixelSize(value: string | null | undefined): { width: number; height: number } | null {
  const match = typeof value === "string" ? PIXEL_SIZE.exec(value) : null;
  if (!match) return null;
  const width = Number(match[1]);
  const height = Number(match[2]);
  return width > 0 && height > 0 ? { width, height } : null;
}

function isAuto(value: string | null | undefined): boolean {
  return typeof value === "string" && value.trim().toLowerCase() === "auto";
}

function same(a: string | null | undefined, b: string | null | undefined): boolean {
  return typeof a === "string" && typeof b === "string" && a.trim().toLowerCase() === b.trim().toLowerCase();
}

function findSame(list: ReadonlyArray<string>, value: string | null | undefined): string | null {
  return list.find((entry) => same(entry, value)) ?? null;
}

// Normalizes "720p" and "1K"/"4k" (4k ≈ 2160p) onto one scale for sorting and nearest-match.
export function mediaTierMagnitude(tier: string): number | null {
  const match = /^\s*(\d+(?:\.\d+)?)\s*([kp])\s*$/i.exec(tier);
  if (!match) return null;
  const n = Number(match[1]);
  return match[2]?.toLowerCase() === "k" ? n * 540 : n;
}

export function isLargeMediaTier(tier: string | null | undefined): boolean {
  if (!tier) return false;
  const magnitude = mediaTierMagnitude(tier);
  return magnitude !== null && magnitude >= 2160;
}

export function mediaStudioTiers(model: MediaModelCapability | null | undefined): string[] {
  const tiers = listOf(model?.resolutions).filter((r) => !isAuto(r) && !isMediaPixelSize(r));
  return tiers
    .map((tier, index) => ({ tier, index, magnitude: mediaTierMagnitude(tier) }))
    .sort((a, b) => (a.magnitude ?? Number.MAX_SAFE_INTEGER) - (b.magnitude ?? Number.MAX_SAFE_INTEGER) || a.index - b.index)
    .map((entry) => entry.tier);
}

export function defaultMediaStudioTier(tiers: ReadonlyArray<string>): string | null {
  return tiers.find((tier) => !isLargeMediaTier(tier)) ?? tiers[0] ?? null;
}

const QUALITY_RANK: Readonly<Record<string, number>> = { low: 0, draft: 0, standard: 1, medium: 1, high: 2, hd: 2, ultra: 3 };

export function defaultMediaStudioQuality(qualities: ReadonlyArray<string>): string | null {
  return findSame(qualities, "auto") ?? findSame(qualities, "medium") ?? findSame(qualities, "standard") ?? qualities[0] ?? null;
}

function isJpeg(format: string | null | undefined): boolean {
  const lower = format?.trim().toLowerCase();
  return lower === "jpeg" || lower === "jpg";
}

export function mediaStudioFormats(model: MediaModelCapability | null | undefined, transparentBackground: boolean): string[] {
  const formats = [...mediaModelOutputFormats(model)];
  return transparentBackground ? formats.filter((f) => !isJpeg(f)) : formats;
}

export function defaultMediaStudioFormat(formats: ReadonlyArray<string>): string | null {
  return findSame(formats, "png") ?? findSame(formats, "webp") ?? formats[0] ?? null;
}

export function mediaStudioSupportsTransparent(model: MediaModelCapability | null | undefined): boolean {
  if (!model?.supportsTransparentBackground) return false;
  const formats = mediaModelOutputFormats(model);
  return formats.length === 0 || formats.some((f) => !isJpeg(f));
}

export interface MediaStudioEffectiveOptions {
  readonly aspectRatio: string | null;
  readonly tier: string | null;
  readonly resolution: string | null;
  readonly quality: string | null;
  readonly outputFormat: string | null;
  readonly transparentBackground: boolean;
  readonly durationSeconds: number | null;
}

function pixelSizeForShape(model: MediaModelCapability, ratio: string | null): string | null {
  if (!ratio) return null;
  const target = ratioValue(ratio);
  if (target === null) return null;
  for (const r of listOf(model.resolutions)) {
    const size = parsePixelSize(r);
    if (size && Math.abs(size.width / size.height - target) < 0.01) return r;
  }
  return null;
}

function ratioValue(ratio: string): number | null {
  const match = /^\s*(\d+(?:\.\d+)?)\s*:\s*(\d+(?:\.\d+)?)\s*$/.exec(ratio);
  if (!match) return null;
  const a = Number(match[1]);
  const b = Number(match[2]);
  return a > 0 && b > 0 ? a / b : null;
}

// Older hosts without outputSizes ignore aspectRatio and only honor pixel resolution strings.
export function mediaStudioShapes(model: MediaModelCapability | null | undefined): string[] {
  const ratios = [...listOf(model?.aspectRatios)];
  if (!model || mediaModelOutputSizes(model).length > 0) return ratios;
  if (!listOf(model.resolutions).some((r) => isMediaPixelSize(r))) return ratios;
  const matched = ratios.filter((r) => pixelSizeForShape(model, r) !== null);
  return matched.length > 0 ? matched : ratios;
}

export function mediaStudioEffectiveOptions(
  draft: Pick<MediaStudioDraft, "aspectRatio" | "resolution" | "quality" | "outputFormat" | "transparentBackground" | "durationSeconds" | "mode">,
  model: MediaModelCapability | null | undefined,
): MediaStudioEffectiveOptions {
  if (!model) {
    return { aspectRatio: null, tier: null, resolution: null, quality: null, outputFormat: null, transparentBackground: false, durationSeconds: null };
  }
  const aspectRatio = findSame(mediaStudioShapes(model), draft.aspectRatio);
  const tiers = mediaStudioTiers(model);
  const tier = tiers.length > 0 ? (findSame(tiers, draft.resolution) ?? defaultMediaStudioTier(tiers)) : null;
  // An explicit pixel size or "auto" the model lists (a Mobile pick, an older draft) is still honoured as is.
  const explicit = !findSame(tiers, draft.resolution) ? findSame(listOf(model.resolutions), draft.resolution) : null;
  const resolution = explicit ?? tier ?? pixelSizeForShape(model, aspectRatio);
  const qualities = mediaModelQualities(model);
  const quality = qualities.length > 0 ? (findSame(qualities, draft.quality) ?? defaultMediaStudioQuality(qualities)) : null;
  const transparentBackground = draft.mode !== "video" && draft.transparentBackground && mediaStudioSupportsTransparent(model);
  const formats = mediaStudioFormats(model, transparentBackground);
  const outputFormat = formats.length > 0 ? (findSame(formats, draft.outputFormat) ?? defaultMediaStudioFormat(formats)) : null;
  const durations = listOf(model.durationsSeconds);
  const durationSeconds =
    durations.length === 0 ? null : draft.durationSeconds !== null && durations.includes(draft.durationSeconds) ? draft.durationSeconds : (durations[0] ?? null);
  return { aspectRatio, tier, resolution, quality, outputFormat, transparentBackground, durationSeconds };
}

export interface MediaStudioExpectedOutput {
  readonly aspectRatio: string | null;
  readonly tier: string | null;
  readonly width: number | null;
  readonly height: number | null;
  readonly approximate: boolean;
  readonly modelDecides: boolean;
}

export function mediaStudioExpectedOutput(
  draft: Pick<MediaStudioDraft, "aspectRatio" | "resolution" | "quality" | "outputFormat" | "transparentBackground" | "durationSeconds" | "mode">,
  model: MediaModelCapability | null | undefined,
): MediaStudioExpectedOutput {
  const effective = mediaStudioEffectiveOptions(draft, model);
  const base = { aspectRatio: effective.aspectRatio, tier: effective.tier };
  const unknown: MediaStudioExpectedOutput = { ...base, width: null, height: null, approximate: false, modelDecides: true };
  if (!model) return unknown;
  const pixels = parsePixelSize(effective.resolution);
  if (pixels) return { ...base, ...pixels, approximate: false, modelDecides: false };
  const ratio = effective.aspectRatio;
  const sizes = mediaModelOutputSizes(model).filter((s) => (ratio ? same(s.aspectRatio, ratio) : false));
  const match = effective.tier
    ? (sizes.find((s) => same(s.resolution, effective.tier)) ?? sizes.find((s) => !s.resolution))
    : (sizes.find((s) => !s.resolution) ?? sizes[0]);
  if (!match || match.width <= 0 || match.height <= 0) return unknown;
  return { ...base, width: match.width, height: match.height, approximate: model.outputSizesApproximate === true, modelDecides: false };
}

export type MediaStudioOptionField = "aspectRatio" | "resolution" | "quality" | "outputFormat" | "transparentBackground" | "durationSeconds";

export interface MediaStudioOptionChange {
  readonly field: MediaStudioOptionField;
  readonly from: string | number | boolean;
  readonly to: string | number | boolean | null;
}

function nearestRatio(list: ReadonlyArray<string>, from: string): string | null {
  const target = ratioValue(from);
  if (target === null) return list[0] ?? null;
  let best: string | null = null;
  let bestDistance = Number.POSITIVE_INFINITY;
  for (const r of list) {
    const value = ratioValue(r);
    if (value === null) continue;
    const distance = Math.abs(Math.log(value) - Math.log(target));
    if (distance < bestDistance - 1e-9) {
      best = r;
      bestDistance = distance;
    }
  }
  return best ?? list[0] ?? null;
}

function nearestTier(tiers: ReadonlyArray<string>, from: string): string | null {
  const target = mediaTierMagnitude(from);
  if (target === null) return defaultMediaStudioTier(tiers);
  let best: string | null = null;
  let bestDistance = Number.POSITIVE_INFINITY;
  // Tiers come smallest first, so a tie keeps the smaller (cheaper) one.
  for (const tier of tiers) {
    const magnitude = mediaTierMagnitude(tier);
    if (magnitude === null) continue;
    const distance = Math.abs(magnitude - target);
    if (distance < bestDistance) {
      best = tier;
      bestDistance = distance;
    }
  }
  return best ?? defaultMediaStudioTier(tiers);
}

function nearestQuality(qualities: ReadonlyArray<string>, from: string): string | null {
  const target = QUALITY_RANK[from.trim().toLowerCase()];
  if (target === undefined) return defaultMediaStudioQuality(qualities);
  let best: string | null = null;
  let bestDistance = Number.POSITIVE_INFINITY;
  for (const q of qualities) {
    const rank = QUALITY_RANK[q.trim().toLowerCase()];
    if (rank === undefined) continue;
    const distance = Math.abs(rank - target);
    if (distance < bestDistance) {
      best = q;
      bestDistance = distance;
    }
  }
  return best ?? defaultMediaStudioQuality(qualities);
}

function nearestDuration(durations: ReadonlyArray<number>, from: number): number | null {
  let best: number | null = null;
  for (const d of durations) {
    if (best === null || Math.abs(d - from) < Math.abs(best - from)) best = d;
  }
  return best;
}

export interface MediaStudioModelSwitch {
  readonly draft: MediaStudioDraft;
  readonly changes: ReadonlyArray<MediaStudioOptionChange>;
}

function sameValue(a: string | number | boolean | null, b: string | number | boolean | null): boolean {
  if (typeof a === "string" && typeof b === "string") return same(a, b);
  return a === b;
}

export function withMediaStudioModel(
  draft: MediaStudioDraft,
  previous: MediaModelCapability | null | undefined,
  next: MediaModelCapability,
): MediaStudioModelSwitch {
  const before = mediaStudioEffectiveOptions(draft, previous);
  const ratios = mediaStudioShapes(next);
  const tiers = mediaStudioTiers(next);
  const qualities = mediaModelQualities(next);
  const durations = listOf(next.durationsSeconds);
  // Only what the person chose is carried; an option left on its default stays on the new model's default.
  const keptSize = isMediaPixelSize(draft.resolution) || isAuto(draft.resolution);
  const wantTier = keptSize ? null : draft.resolution;

  const aspectRatio =
    ratios.length === 0 || !draft.aspectRatio ? draft.aspectRatio : (findSame(ratios, draft.aspectRatio) ?? nearestRatio(ratios, draft.aspectRatio));
  const resolution =
    tiers.length === 0 ? (keptSize ? null : draft.resolution) : wantTier ? (findSame(tiers, wantTier) ?? nearestTier(tiers, wantTier)) : null;
  const quality = qualities.length === 0 || !draft.quality ? draft.quality : (findSame(qualities, draft.quality) ?? nearestQuality(qualities, draft.quality));
  const durationSeconds =
    durations.length === 0 || draft.durationSeconds === null
      ? draft.durationSeconds
      : durations.includes(draft.durationSeconds)
        ? draft.durationSeconds
        : nearestDuration(durations, draft.durationSeconds);
  const transparentBackground = draft.transparentBackground;
  const formats = mediaStudioFormats(next, transparentBackground && mediaStudioSupportsTransparent(next));
  const outputFormat = formats.length === 0 || !draft.outputFormat ? draft.outputFormat : (findSame(formats, draft.outputFormat) ?? defaultMediaStudioFormat(formats));

  const nextDraft: MediaStudioDraft = {
    ...draft,
    provider: next.provider,
    modelId: next.modelId,
    aspectRatio,
    resolution,
    quality,
    outputFormat,
    transparentBackground,
    durationSeconds,
  };
  const after = mediaStudioEffectiveOptions(nextDraft, next);
  const changes: MediaStudioOptionChange[] = [];
  const compare = (
    field: MediaStudioOptionField,
    chosen: string | number | boolean | null,
    from: string | number | boolean | null,
    to: string | number | boolean | null,
  ) => {
    if (from === null || from === false || sameValue(from, to)) return;
    // Only a value the person chose and had in effect counts: a default (or one the previous model ignored) was not theirs to lose.
    if (!sameValue(chosen, from)) return;
    changes.push({ field, from, to });
  };
  if (previous) {
    compare("aspectRatio", draft.aspectRatio, before.aspectRatio, after.aspectRatio);
    compare("resolution", draft.resolution, before.tier, after.tier);
    compare("quality", draft.quality, before.quality, after.quality);
    compare("outputFormat", draft.outputFormat, before.outputFormat, after.outputFormat);
    compare("transparentBackground", draft.transparentBackground, before.transparentBackground, after.transparentBackground);
    compare("durationSeconds", draft.durationSeconds, before.durationSeconds, after.durationSeconds);
  }
  return { draft: nextDraft, changes };
}

export function withMediaStudioShape(draft: MediaStudioDraft, aspectRatio: string): MediaStudioDraft {
  const resolution = isMediaPixelSize(draft.resolution) || isAuto(draft.resolution) ? null : draft.resolution;
  if (draft.aspectRatio === aspectRatio && resolution === draft.resolution) return draft;
  return { ...draft, aspectRatio, resolution };
}

export function withMediaStudioTransparent(draft: MediaStudioDraft, model: MediaModelCapability | null | undefined, on: boolean): MediaStudioDraft {
  if (!on) return draft.transparentBackground ? { ...draft, transparentBackground: false } : draft;
  const formats = mediaStudioFormats(model, true);
  const outputFormat = isJpeg(draft.outputFormat) ? defaultMediaStudioFormat(formats) : draft.outputFormat;
  return { ...draft, transparentBackground: true, outputFormat };
}

// Prompts, references and masks are never persisted in option memory.
export interface MediaStudioRememberedOptions {
  readonly provider: string | null;
  readonly modelId: string | null;
  readonly aspectRatio: string | null;
  readonly resolution: string | null;
  readonly quality: string | null;
  readonly outputFormat: string | null;
  readonly transparentBackground: boolean;
  readonly count: number;
  readonly durationSeconds: number | null;
  readonly audio: boolean;
}

export type MediaStudioOptionsMemory = Readonly<Partial<Record<MediaStudioMode, MediaStudioRememberedOptions>>>;

export const MEDIA_STUDIO_OPTIONS_STORAGE_KEY = "goat2.mediaStudio.options.v1";

const MODES: ReadonlyArray<MediaStudioMode> = ["image", "edit", "video"];

export function mediaStudioRememberedOptions(draft: MediaStudioDraft): MediaStudioRememberedOptions {
  return {
    provider: draft.provider,
    modelId: draft.modelId,
    aspectRatio: draft.aspectRatio,
    resolution: draft.resolution,
    quality: draft.quality,
    outputFormat: draft.outputFormat,
    transparentBackground: draft.transparentBackground,
    count: draft.count,
    durationSeconds: draft.durationSeconds,
    audio: draft.audio,
  };
}

function sameRemembered(a: MediaStudioRememberedOptions | undefined, b: MediaStudioRememberedOptions): boolean {
  if (!a) return false;
  return (Object.keys(b) as Array<keyof MediaStudioRememberedOptions>).every((key) => a[key] === b[key]);
}

export function rememberMediaStudioOptions(memory: MediaStudioOptionsMemory, draft: MediaStudioDraft): MediaStudioOptionsMemory {
  const next = mediaStudioRememberedOptions(draft);
  if (sameRemembered(memory[draft.mode], next)) return memory;
  return { ...memory, [draft.mode]: next };
}

export function withRememberedMediaStudioOptions(draft: MediaStudioDraft, memory: MediaStudioOptionsMemory, mode: MediaStudioMode = draft.mode): MediaStudioDraft {
  const remembered = memory[mode];
  if (!remembered) return draft;
  return { ...draft, ...remembered, mode };
}

function str(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 && value.length <= 200 ? value : null;
}

function parseOne(value: unknown): MediaStudioRememberedOptions | null {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return null;
  const v = value as Record<string, unknown>;
  const count = typeof v.count === "number" && Number.isInteger(v.count) && v.count >= 1 && v.count <= 4 ? v.count : 1;
  const duration = typeof v.durationSeconds === "number" && Number.isFinite(v.durationSeconds) && v.durationSeconds > 0 ? v.durationSeconds : null;
  const modelId = str(v.modelId);
  return {
    provider: modelId ? str(v.provider) : null,
    modelId,
    aspectRatio: str(v.aspectRatio),
    resolution: str(v.resolution),
    quality: str(v.quality),
    outputFormat: str(v.outputFormat),
    transparentBackground: v.transparentBackground === true,
    count,
    durationSeconds: duration,
    audio: v.audio !== false,
  };
}

export function parseMediaStudioOptionsMemory(raw: string | null | undefined): MediaStudioOptionsMemory {
  if (!raw) return {};
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return {};
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return {};
  const out: Partial<Record<MediaStudioMode, MediaStudioRememberedOptions>> = {};
  for (const mode of MODES) {
    const one = parseOne((parsed as Record<string, unknown>)[mode]);
    if (one) out[mode] = one;
  }
  return out;
}

export function serializeMediaStudioOptionsMemory(memory: MediaStudioOptionsMemory): string {
  const out: Record<string, MediaStudioRememberedOptions> = {};
  for (const mode of MODES) {
    const one = memory[mode];
    if (one) out[mode] = mediaStudioRememberedOptions({ ...one, mode, prompt: "", references: [], maskPath: null });
  }
  return JSON.stringify(out);
}
