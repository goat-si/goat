// Media Studio option rules shared by Web and Mobile: which shape, resolution tier, quality and format a model offers,
// what size the draft will produce, how a model switch carries the options over (and what it had to change), and the
// per-mode option memory a platform keeps across restarts. Prompts, references and masks are never part of the memory.
import type { MediaModelCapability, MediaOutputSize } from "@goat2/contracts-rs";
import type { MediaStudioDraft, MediaStudioMode } from "./mediaStudioDraft.ts";

/** The capability lists a host older than the option fields leaves out; each reads as "no choice". */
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

/** A pixel string such as "1024x1024" (a size, never a tier people pick). */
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

/**
 * Rough size of a tier for ordering and nearest-match: "720p" is its short side, "1K" or "4k" is counted on the same
 * scale (4k ≈ 2160p), so mixed video lists such as 1080p and 4k still sort. Unknown names return null.
 */
export function mediaTierMagnitude(tier: string): number | null {
  const match = /^\s*(\d+(?:\.\d+)?)\s*([kp])\s*$/i.exec(tier);
  if (!match) return null;
  const n = Number(match[1]);
  return match[2]?.toLowerCase() === "k" ? n * 540 : n;
}

/** 4K, 8K and 2160p or more: always a deliberate choice, and the UI says it takes longer and may cost more. */
export function isLargeMediaTier(tier: string | null | undefined): boolean {
  if (!tier) return false;
  const magnitude = mediaTierMagnitude(tier);
  return magnitude !== null && magnitude >= 2160;
}

/**
 * The output tiers people choose between (1K, 2K, 720p), smallest first. "auto" and pixel strings are left out: for
 * those models the shape decides the size.
 */
export function mediaStudioTiers(model: MediaModelCapability | null | undefined): string[] {
  const tiers = listOf(model?.resolutions).filter((r) => !isAuto(r) && !isMediaPixelSize(r));
  return tiers
    .map((tier, index) => ({ tier, index, magnitude: mediaTierMagnitude(tier) }))
    .sort((a, b) => (a.magnitude ?? Number.MAX_SAFE_INTEGER) - (b.magnitude ?? Number.MAX_SAFE_INTEGER) || a.index - b.index)
    .map((entry) => entry.tier);
}

/** The cheaper tier a model offers: its smallest, never 4K or 8K unless that is all it has. */
export function defaultMediaStudioTier(tiers: ReadonlyArray<string>): string | null {
  return tiers.find((tier) => !isLargeMediaTier(tier)) ?? tiers[0] ?? null;
}

const QUALITY_RANK: Readonly<Record<string, number>> = { low: 0, draft: 0, standard: 1, medium: 1, high: 2, hd: 2, ultra: 3 };

/** The quality a model starts on: auto when offered, then medium or standard, then its first. */
export function defaultMediaStudioQuality(qualities: ReadonlyArray<string>): string | null {
  return findSame(qualities, "auto") ?? findSame(qualities, "medium") ?? findSame(qualities, "standard") ?? qualities[0] ?? null;
}

function isJpeg(format: string | null | undefined): boolean {
  const lower = format?.trim().toLowerCase();
  return lower === "jpeg" || lower === "jpg";
}

/** Formats the model writes; a transparent background leaves JPEG out. */
export function mediaStudioFormats(model: MediaModelCapability | null | undefined, transparentBackground: boolean): string[] {
  const formats = [...mediaModelOutputFormats(model)];
  return transparentBackground ? formats.filter((f) => !isJpeg(f)) : formats;
}

export function defaultMediaStudioFormat(formats: ReadonlyArray<string>): string | null {
  return findSame(formats, "png") ?? findSame(formats, "webp") ?? formats[0] ?? null;
}

/** The model can return a transparent background (and writes at least one format that keeps it). */
export function mediaStudioSupportsTransparent(model: MediaModelCapability | null | undefined): boolean {
  if (!model?.supportsTransparentBackground) return false;
  const formats = mediaModelOutputFormats(model);
  return formats.length === 0 || formats.some((f) => !isJpeg(f));
}

/** The options the draft actually runs with on this model: what the request sends and the UI shows as chosen. */
export interface MediaStudioEffectiveOptions {
  /** Null when the model offers no shape choice (it decides). */
  readonly aspectRatio: string | null;
  /** The chosen tier in the model's spelling, or null when the model has no tiers. */
  readonly tier: string | null;
  /** The resolution value the request sends: the tier, an explicit pixel size or "auto" kept from an older draft, or the size the shape maps to. */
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

/**
 * The shapes people can pick. A model that names its sizes as pixel strings and sends no outputSizes (an older host)
 * offers only the shapes one of those strings matches, because that host ignores the shape and sends only the size.
 */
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

/** What the draft will produce on this model: shape, tier and, when known, width x height. */
export interface MediaStudioExpectedOutput {
  readonly aspectRatio: string | null;
  readonly tier: string | null;
  readonly width: number | null;
  readonly height: number | null;
  /** The size is a target the host asks for; the result is usually close but not guaranteed. */
  readonly approximate: boolean;
  /** No size is known: the model decides. */
  readonly modelDecides: boolean;
}

/** The one place that answers "what will I get" for a draft and model (the size result line on every platform). */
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

/** One option a model switch could not keep: its value before, and the value it runs with now (null: the model sets it). */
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
  /** Options the new model could not keep as they were, for one quiet line in the UI. Empty when everything carried over. */
  readonly changes: ReadonlyArray<MediaStudioOptionChange>;
}

function sameValue(a: string | number | boolean | null, b: string | number | boolean | null): boolean {
  if (typeof a === "string" && typeof b === "string") return same(a, b);
  return a === b;
}

/**
 * Picks `next` for the draft. Shape, tier, quality, format, transparency and length carry over when the new model
 * supports them; otherwise the nearest valid value is chosen and reported in `changes`. An option the new model offers
 * no choice for keeps the person's value in the draft (it comes back on a model that has it) and is reported as set
 * by the model.
 */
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
  const wantRatio = before.aspectRatio ?? draft.aspectRatio;
  const wantTier = before.tier ?? (findSame(tiers, draft.resolution) ? draft.resolution : null);
  const wantQuality = before.quality ?? draft.quality;
  const wantDuration = before.durationSeconds ?? draft.durationSeconds;

  const aspectRatio =
    ratios.length === 0 || !wantRatio ? draft.aspectRatio : (findSame(ratios, wantRatio) ?? nearestRatio(ratios, wantRatio));
  const resolution =
    tiers.length === 0
      ? isMediaPixelSize(draft.resolution) || isAuto(draft.resolution)
        ? null
        : draft.resolution
      : wantTier
        ? (findSame(tiers, wantTier) ?? nearestTier(tiers, wantTier))
        : defaultMediaStudioTier(tiers);
  const quality = qualities.length === 0 || !wantQuality ? draft.quality : (findSame(qualities, wantQuality) ?? nearestQuality(qualities, wantQuality));
  const durationSeconds =
    durations.length === 0 || wantDuration === null ? draft.durationSeconds : durations.includes(wantDuration) ? wantDuration : nearestDuration(durations, wantDuration);
  const transparentBackground = draft.transparentBackground;
  const formats = mediaStudioFormats(next, transparentBackground && mediaStudioSupportsTransparent(next));
  const wantFormat = before.outputFormat ?? draft.outputFormat;
  const outputFormat = formats.length === 0 || !wantFormat ? draft.outputFormat : (findSame(formats, wantFormat) ?? defaultMediaStudioFormat(formats));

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

/** Picking a shape drops an explicit pixel size or "auto" kept from an older draft, so the shape decides the size again. */
export function withMediaStudioShape(draft: MediaStudioDraft, aspectRatio: string): MediaStudioDraft {
  const resolution = isMediaPixelSize(draft.resolution) || isAuto(draft.resolution) ? null : draft.resolution;
  if (draft.aspectRatio === aspectRatio && resolution === draft.resolution) return draft;
  return { ...draft, aspectRatio, resolution };
}

/** Turning a transparent background on moves a JPEG choice to a format that keeps it. */
export function withMediaStudioTransparent(draft: MediaStudioDraft, model: MediaModelCapability | null | undefined, on: boolean): MediaStudioDraft {
  if (!on) return draft.transparentBackground ? { ...draft, transparentBackground: false } : draft;
  const formats = mediaStudioFormats(model, true);
  const outputFormat = isJpeg(draft.outputFormat) ? defaultMediaStudioFormat(formats) : draft.outputFormat;
  return { ...draft, transparentBackground: true, outputFormat };
}

// ---- Per-mode option memory -------------------------------------------------------------------------------------

/** The options a mode remembers across restarts. Prompts, references and masks are never remembered. */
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

/** Storage key platforms use for the memory (Web localStorage, Mobile preferences). */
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

/** The memory with the draft's mode updated; the same object when nothing changed (callers skip the write). */
export function rememberMediaStudioOptions(memory: MediaStudioOptionsMemory, draft: MediaStudioDraft): MediaStudioOptionsMemory {
  const next = mediaStudioRememberedOptions(draft);
  if (sameRemembered(memory[draft.mode], next)) return memory;
  return { ...memory, [draft.mode]: next };
}

/** The draft with the remembered options of `mode` applied (prompt, references and mask stay as they are). */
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

/** Reads stored memory; anything malformed is dropped, so a bad value never breaks the studio. */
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

