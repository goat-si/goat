#!/usr/bin/env node
// Verifies bundled provider manifests against live public model catalogs with fail-closed sanity guards.
// Node built-ins only.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

export const DEFAULT_CATALOG_URL = "https://models.dev/api.json";
export const DEFAULT_MAX_FEED_AGE_MS = 7 * 24 * 60 * 60 * 1000;
export const DEFAULT_MAX_CLOCK_SKEW_MS = 5 * 60 * 1000;
export const DEFAULT_FETCH_TIMEOUT_MS = 15_000;
export const MAX_CATALOG_BYTES = 16 * 1024 * 1024;
export const MAX_RELEASE_DROP_RATIO = 0.5;

export const ALLOWED_SPEED_TIER_MODES: ReadonlySet<string> = new Set([
  "fast", "ultrafast", "priority", "flex", "standard", "default", "turbo", "batch", "scale",
  "fastmode", "servicetier", "additionalspeedtiers", "speedtier", "speedtiers", "ultracode", "ultrathink",
]);
const EXPERIMENTAL_MARKERS: ReadonlySet<string> = new Set([
  "experimental", "exp", "preview", "alpha", "beta", "canary", "nightly", "unstable", "internal", "rc",
]);
const MANIFEST_TO_CATALOG_PROVIDERS: Readonly<Record<string, readonly string[]>> = {
  claudeagent: ["anthropic", "claude", "claudeagent"], claudecloud: ["anthropic", "claude", "claudecloud"],
  codex: ["openai", "codex"], codexcloud: ["openai", "codex"],
  gemini: ["google", "gemini"], antigravity: ["google", "antigravity"], grok: ["xai", "grok"],
};
const ISO_DATE_RE = /^\d{4}-\d{2}-\d{2}(?:[T ]\d{2}:\d{2}(?::\d{2}(?:\.\d+)?)?(?:Z|[+-]\d{2}:?\d{2})?)$/;
const HTTP_DATE_RE = /^(?:Mon|Tue|Wed|Thu|Fri|Sat|Sun), \d{2} (?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) \d{4} \d{2}:\d{2}:\d{2} GMT$/;

export type ModelStability = "ga" | "experimental";
export type CheckSeverity = "error" | "warning";
export type FindingCode =
  | "malformed_manifest" | "malformed_catalog" | "truncated_catalog"
  | "missing_feed_timestamp" | "invalid_feed_timestamp" | "expired_feed"
  | "release_drop_exceeded" | "invalid_min_version" | "min_version_major_jump"
  | "duplicate_slug" | "contradictory_duplicate_slug" | "contradictory_alias"
  | "stability_drift" | "fetch_failed";

export interface CatalogFinding { readonly code: FindingCode; readonly severity: CheckSeverity; readonly where: string; readonly message: string }
export interface Semver { readonly major: number; readonly minor: number; readonly patch: number }
export interface NormalizedModelEntry {
  readonly slug: string; readonly canonicalSlug: string; readonly name: string; readonly provider: string;
  readonly status: string; readonly stability: ModelStability; readonly speedTierModes: readonly string[];
  readonly aliases: readonly string[]; readonly minVersion?: string; readonly profile?: string;
  readonly contextWindowTokens?: number; readonly deprecated: boolean;
}
export interface BundledManifest {
  readonly provider: string; readonly sourcePath: string; readonly defaultChat?: string;
  readonly profiles: ReadonlySet<string>; readonly models: readonly NormalizedModelEntry[];
}
export interface CatalogFeed {
  readonly source: string; readonly fetchedAt?: string; readonly expiresAt?: string;
  readonly models: readonly NormalizedModelEntry[]; readonly baselineReleaseCount?: number;
}
export interface VerifyOptions {
  readonly nowMs: number; readonly maxFeedAgeMs?: number; readonly maxClockSkewMs?: number;
  readonly baselineReleaseCount?: number; readonly maxReleaseDropRatio?: number;
}
export interface VerifyReport {
  readonly ok: boolean; readonly manifestsChecked: number; readonly catalogModelsChecked: number;
  readonly findings: readonly CatalogFinding[];
}

const fail = (code: FindingCode, where: string, message: string, severity: CheckSeverity = "error"): CatalogFinding => ({ code, severity, where, message });
const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const trimmedString = (v: unknown): string | undefined => (typeof v === "string" && v.trim().length > 0 ? v.trim() : undefined);
const readAliases = (raw: unknown): string[] => (Array.isArray(raw) ? raw.map(trimmedString).filter((v): v is string => v !== undefined) : []);
const providerSlugKey = (provider: string, canonicalSlug: string): string => `${provider.toLowerCase()}\0${canonicalSlug}`;

export const canonicalizeSlug = (slug: string): string => slug.trim().replace(/\[[^\]]*\]$/, "").trim().toLowerCase();

export function parseStrictTimestampMs(raw: string): number | null {
  const text = raw.trim();
  if (!ISO_DATE_RE.test(text) && !HTTP_DATE_RE.test(text)) return null;
  const ms = Date.parse(text);
  return Number.isFinite(ms) ? ms : null;
}

export function parseStrictSemver(raw: string): Semver | null {
  const m = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.exec(raw.trim());
  if (!m) return null;
  const [major, minor, patch] = [Number(m[1]), Number(m[2]), Number(m[3])];
  return Number.isSafeInteger(major) && Number.isSafeInteger(minor) && Number.isSafeInteger(patch) ? { major, minor, patch } : null;
}

function hasExperimentalToken(raw: string): boolean {
  const tokens = raw.toLowerCase().split(/[-_./:@\s]+/).filter((t) => t.length > 0);
  return tokens.some((t) => EXPERIMENTAL_MARKERS.has(t) && !ALLOWED_SPEED_TIER_MODES.has(t));
}

function extractSpeedTierModes(entry: Record<string, unknown>, profileObj?: Record<string, unknown>): string[] {
  const modes = new Set<string>();
  const add = (raw: unknown) => { const lower = trimmedString(raw)?.toLowerCase(); if (lower && ALLOWED_SPEED_TIER_MODES.has(lower)) modes.add(lower); };
  const collect = (raw: unknown) => {
    if (!Array.isArray(raw)) return;
    for (const item of raw) add(typeof item === "string" ? item : isRecord(item) ? (item.id ?? item.name) : undefined);
  };
  for (const box of [entry, profileObj]) {
    if (!box) continue;
    for (const key of ["additionalSpeedTiers", "speedTiers", "serviceTiers", "modes"]) collect(box[key]);
    for (const key of ["speedTier", "serviceTier", "defaultServiceTier"]) add(box[key]);
    const caps = isRecord(box.capabilities) ? box.capabilities : undefined;
    if (caps?.supportsFastMode === true) modes.add("fastmode");
    collect(caps?.additionalSpeedTiers);
    if (Array.isArray(caps?.optionDescriptors)) {
      for (const desc of caps.optionDescriptors) {
        if (!isRecord(desc)) continue;
        add(desc.id);
        if (Array.isArray(desc.options)) for (const opt of desc.options) if (isRecord(opt)) add(opt.id);
      }
    }
  }
  return [...modes].sort();
}

export function classifyModelStability(
  slug: string,
  entry: Record<string, unknown>,
  profileObj?: Record<string, unknown>,
): { readonly stability: ModelStability; readonly speedTierModes: readonly string[] } {
  const speedTierModes = extractSpeedTierModes(entry, profileObj);
  if (entry.experimental === true) return { stability: "experimental", speedTierModes };
  for (const field of [entry.status, entry.stage, entry.releaseChannel, entry.channel]) {
    const val = trimmedString(field);
    if (val && hasExperimentalToken(val)) return { stability: "experimental", speedTierModes };
  }
  return { stability: hasExperimentalToken(canonicalizeSlug(slug)) ? "experimental" : "ga", speedTierModes };
}

function readMinVersion(entry: Record<string, unknown>): string | undefined {
  const direct = trimmedString(entry.minVersion);
  if (direct) return direct;
  if (!isRecord(entry.adapter)) return undefined;
  for (const val of Object.values(entry.adapter)) {
    const nested = isRecord(val) ? trimmedString(val.minVersion) : undefined;
    if (nested) return nested;
  }
  return undefined;
}

function readContextWindow(entry: Record<string, unknown>, profileObj?: Record<string, unknown>): number | undefined {
  const limit = isRecord(entry.limit) ? entry.limit : undefined;
  const adapter = isRecord(profileObj?.adapter) ? profileObj.adapter : undefined;
  const claude = isRecord(adapter?.claudeCode) ? adapter.claudeCode : undefined;
  for (const c of [entry.contextWindowTokens, entry.contextWindow, entry.max_input_tokens, limit?.context, claude?.fixedContextWindowTokens]) {
    if (typeof c === "number" && Number.isFinite(c) && c > 0) return Math.floor(c);
  }
  return undefined;
}

function buildEntry(
  slug: string,
  item: Record<string, unknown>,
  provider: string,
  defaultStatus: string,
  profileName?: string,
  profileObj?: Record<string, unknown>,
): NormalizedModelEntry {
  const { stability, speedTierModes } = classifyModelStability(slug, item, profileObj);
  const status = (trimmedString(item.status) ?? defaultStatus).toLowerCase();
  return {
    slug, canonicalSlug: canonicalizeSlug(slug), name: trimmedString(item.name) ?? slug, provider, status,
    stability, speedTierModes, aliases: readAliases(item.aliases), minVersion: readMinVersion(item),
    profile: profileName, contextWindowTokens: readContextWindow(item, profileObj),
    deprecated: status === "deprecated" || status === "retired" || item.deprecated === true || trimmedString(item.deprecation_date) !== undefined,
  };
}

export function parseBundledManifest(
  raw: unknown,
  sourcePath: string,
  providerOverride?: string,
): { readonly manifest: BundledManifest | null; readonly findings: readonly CatalogFinding[] } {
  const findings: CatalogFinding[] = [];
  if (!isRecord(raw)) return { manifest: null, findings: [fail("malformed_manifest", sourcePath, "Manifest root must be a JSON object.")] };
  const inferred = /^model-manifest\.([^.]+)\.json$/.exec(NodePath.basename(sourcePath))?.[1] ?? "unknown";
  const provider = providerOverride ?? trimmedString(raw.provider) ?? inferred;
  const profilesObj = isRecord(raw.profiles) ? raw.profiles : {};
  const profiles = new Set<string>(Object.keys(profilesObj));
  if (!Array.isArray(raw.models) || raw.models.length === 0) {
    return { manifest: null, findings: [fail("malformed_manifest", sourcePath, "Manifest must contain a non-empty models array.")] };
  }
  const models: NormalizedModelEntry[] = [];
  for (let i = 0; i < raw.models.length; i += 1) {
    const item = raw.models[i];
    if (!isRecord(item)) { findings.push(fail("malformed_manifest", `${sourcePath}#models[${i}]`, "Model entry must be an object.")); continue; }
    const slug = trimmedString(item.slug);
    if (!slug) { findings.push(fail("malformed_manifest", `${sourcePath}#models[${i}]`, "Model entry is missing a non-empty slug.")); continue; }
    const profileName = trimmedString(item.profile);
    const profileObj = profileName && isRecord(profilesObj[profileName]) ? (profilesObj[profileName] as Record<string, unknown>) : undefined;
    if (profileName && !profileObj) findings.push(fail("malformed_manifest", `${sourcePath}#${slug}`, `Model references unknown profile "${profileName}".`));
    models.push(buildEntry(slug, item, provider, "current", profileName, profileObj));
  }
  const defaultChat = isRecord(raw.defaults) ? trimmedString(raw.defaults.chat) : undefined;
  if (defaultChat && !models.some((m) => m.slug === defaultChat)) {
    findings.push(fail("malformed_manifest", sourcePath, `Default chat model "${defaultChat}" is not listed in models[].`));
  }
  return { manifest: { provider, sourcePath, defaultChat, profiles, models }, findings };
}

function parseCatalogEntries(raw: Record<string, unknown>, source: string, findings: CatalogFinding[]): NormalizedModelEntry[] {
  const models: NormalizedModelEntry[] = [];
  if (Array.isArray(raw.models)) {
    const fallbackProvider = trimmedString(raw.provider) ?? "public";
    for (let i = 0; i < raw.models.length; i += 1) {
      const item = raw.models[i];
      if (!isRecord(item)) { findings.push(fail("malformed_catalog", `${source}#models[${i}]`, "Catalog model entry must be an object.")); continue; }
      const slug = trimmedString(item.slug ?? item.id);
      if (!slug) { findings.push(fail("malformed_catalog", `${source}#models[${i}]`, "Catalog model entry is missing a non-empty slug/id.")); continue; }
      models.push(buildEntry(slug, item, trimmedString(item.provider) ?? fallbackProvider, "active"));
    }
    return models;
  }
  const providersMap = isRecord(raw.providers) ? raw.providers : raw;
  for (const [key, value] of Object.entries(providersMap)) {
    if (key === "sample_spec" || !isRecord(value)) continue;
    if (isRecord(value.models)) {
      const providerId = trimmedString(value.id) ?? key;
      for (const [modelKey, modelVal] of Object.entries(value.models)) {
        if (!isRecord(modelVal)) { findings.push(fail("malformed_catalog", `${source}#${providerId}.${modelKey}`, "Provider model entry must be an object.")); continue; }
        models.push(buildEntry(trimmedString(modelVal.id ?? modelVal.slug) ?? modelKey, modelVal, providerId, "active"));
      }
    } else if (typeof value.litellm_provider === "string" || typeof value.max_input_tokens === "number") {
      models.push(buildEntry(key, value, trimmedString(value.litellm_provider) ?? "litellm", "active"));
    }
  }
  return models;
}

export function parseCatalogFeed(
  rawText: string,
  source: string,
  headers?: { readonly fetchedAt?: string; readonly expiresAt?: string },
): { readonly feed: CatalogFeed | null; readonly findings: readonly CatalogFinding[] } {
  const findings: CatalogFinding[] = [];
  if (rawText.trim().length === 0) return { feed: null, findings: [fail("truncated_catalog", source, "Catalog payload is empty.")] };
  let parsed: unknown;
  try { parsed = JSON.parse(rawText); } catch (err) {
    return { feed: null, findings: [fail("malformed_catalog", source, `Catalog payload is not valid JSON: ${err instanceof Error ? err.message : String(err)}`)] };
  }
  if (!isRecord(parsed)) return { feed: null, findings: [fail("malformed_catalog", source, "Catalog root must be a JSON object.")] };
  const models = parseCatalogEntries(parsed, source, findings);
  if (models.length === 0) findings.push(fail("truncated_catalog", source, "Catalog contains zero models."));
  const fetchedAt = trimmedString(parsed.fetchedAt ?? parsed.updatedAt ?? parsed.generatedAt ?? parsed.timestamp) ?? trimmedString(headers?.fetchedAt);
  const expiresAt = trimmedString(parsed.expiresAt) ?? trimmedString(headers?.expiresAt);
  const baselineReleaseCount = typeof parsed.baselineReleaseCount === "number" && Number.isFinite(parsed.baselineReleaseCount)
    ? Math.floor(parsed.baselineReleaseCount)
    : undefined;
  return { feed: { source, fetchedAt, expiresAt, models, baselineReleaseCount }, findings };
}

export function uniqueReleaseCount(models: readonly NormalizedModelEntry[]): number {
  return new Set(models.map((m) => providerSlugKey(m.provider, m.canonicalSlug))).size;
}

export function checkFeedFreshness(
  feed: CatalogFeed,
  nowMs: number,
  maxFeedAgeMs = DEFAULT_MAX_FEED_AGE_MS,
  maxClockSkewMs = DEFAULT_MAX_CLOCK_SKEW_MS,
): CatalogFinding[] {
  const findings: CatalogFinding[] = [];
  if (!Number.isFinite(maxFeedAgeMs) || maxFeedAgeMs <= 0) {
    return [fail("invalid_feed_timestamp", feed.source, `Invalid maxFeedAgeMs (${maxFeedAgeMs}).`)];
  }
  if (!feed.fetchedAt && !feed.expiresAt) {
    return [fail("missing_feed_timestamp", feed.source, "Feed has neither fetchedAt/updatedAt nor expiresAt timestamp (fail-closed).")];
  }
  if (feed.expiresAt) {
    const expiresMs = parseStrictTimestampMs(feed.expiresAt);
    if (expiresMs === null) findings.push(fail("invalid_feed_timestamp", feed.source, `Unparseable expiresAt timestamp "${feed.expiresAt}".`));
    else if (nowMs > expiresMs) findings.push(fail("expired_feed", feed.source, `Feed expired at ${feed.expiresAt}.`));
  }
  if (feed.fetchedAt) {
    const fetchedMs = parseStrictTimestampMs(feed.fetchedAt);
    if (fetchedMs === null) findings.push(fail("invalid_feed_timestamp", feed.source, `Unparseable fetchedAt timestamp "${feed.fetchedAt}".`));
    else if (fetchedMs - nowMs > maxClockSkewMs) findings.push(fail("invalid_feed_timestamp", feed.source, `Feed timestamp ${feed.fetchedAt} is ahead of current time beyond skew tolerance.`));
    else if (nowMs - fetchedMs > maxFeedAgeMs) findings.push(fail("expired_feed", feed.source, `Feed timestamp ${feed.fetchedAt} exceeds max age of ${Math.round(maxFeedAgeMs / 3_600_000)}h.`));
  }
  return findings;
}

function entriesContradict(a: NormalizedModelEntry, b: NormalizedModelEntry): string[] {
  const diffs: string[] = [];
  if (a.status !== b.status) diffs.push(`status (${a.status} vs ${b.status})`);
  if (a.stability !== b.stability) diffs.push(`stability (${a.stability} vs ${b.stability})`);
  if (a.deprecated !== b.deprecated) diffs.push(`deprecated (${a.deprecated} vs ${b.deprecated})`);
  if (a.profile !== b.profile) diffs.push(`profile (${a.profile ?? "none"} vs ${b.profile ?? "none"})`);
  if (a.minVersion !== b.minVersion) diffs.push(`minVersion (${a.minVersion ?? "none"} vs ${b.minVersion ?? "none"})`);
  if (a.contextWindowTokens !== undefined && b.contextWindowTokens !== undefined && a.contextWindowTokens !== b.contextWindowTokens) {
    diffs.push(`contextWindowTokens (${a.contextWindowTokens} vs ${b.contextWindowTokens})`);
  }
  return diffs;
}

export function checkDuplicateSlugs(models: readonly NormalizedModelEntry[], where: string, strictUnique: boolean): CatalogFinding[] {
  const findings: CatalogFinding[] = [];
  const seen = new Map<string, NormalizedModelEntry>();
  const aliasOwner = new Map<string, string>();
  for (const model of models) {
    const key = providerSlugKey(model.provider, model.canonicalSlug);
    const existing = seen.get(key);
    if (existing) {
      const diffs = entriesContradict(existing, model);
      if (diffs.length > 0) findings.push(fail("contradictory_duplicate_slug", `${where}#${model.slug}`, `Contradictory duplicate slug "${model.canonicalSlug}" (${model.provider}): ${diffs.join(", ")}.`));
      else if (strictUnique) findings.push(fail("duplicate_slug", `${where}#${model.slug}`, `Duplicate slug "${model.canonicalSlug}" in manifest.`));
    } else {
      seen.set(key, model);
    }
    for (const alias of model.aliases) {
      const aliasKey = providerSlugKey(model.provider, canonicalizeSlug(alias));
      const owner = aliasOwner.get(aliasKey);
      if (owner && owner !== model.canonicalSlug) findings.push(fail("contradictory_alias", `${where}#${model.slug}`, `Alias "${alias}" maps to both "${owner}" and "${model.canonicalSlug}".`));
      else aliasOwner.set(aliasKey, model.canonicalSlug);
    }
  }
  return findings;
}

export function checkMinVersions(models: readonly NormalizedModelEntry[], where: string, baselineBySlug?: ReadonlyMap<string, Semver>): CatalogFinding[] {
  const findings: CatalogFinding[] = [];
  const byProvider = new Map<string, { readonly model: NormalizedModelEntry; readonly semver: Semver }[]>();
  for (const model of models) {
    if (model.minVersion === undefined) continue;
    const semver = parseStrictSemver(model.minVersion);
    if (!semver) { findings.push(fail("invalid_min_version", `${where}#${model.slug}`, `Invalid minVersion "${model.minVersion}" (expected strict MAJOR.MINOR.PATCH).`)); continue; }
    const prov = model.provider.toLowerCase();
    const list = byProvider.get(prov) ?? [];
    list.push({ model, semver });
    byProvider.set(prov, list);
    const base = baselineBySlug?.get(model.canonicalSlug);
    if (base && semver.major !== base.major) {
      findings.push(fail("min_version_major_jump", `${where}#${model.slug}`, `minVersion major jump on "${model.slug}": ${base.major}.${base.minor}.${base.patch} -> ${model.minVersion}.`));
    }
  }
  for (const list of byProvider.values()) {
    const first = list[0];
    if (!first || list.length < 2) continue;
    let minMajor = first.semver.major;
    for (const entry of list) if (entry.semver.major < minMajor) minMajor = entry.semver.major;
    for (const entry of list) {
      if (entry.semver.major > minMajor) {
        findings.push(fail("min_version_major_jump", `${where}#${entry.model.slug}`, `minVersion "${entry.model.minVersion}" jumps major version above baseline major ${minMajor}.`));
      }
    }
  }
  return findings;
}

export function checkReleaseDrop(baselineCount: number, currentCount: number, where: string, maxDropRatio = MAX_RELEASE_DROP_RATIO): CatalogFinding[] {
  if (currentCount <= 0) return [fail("truncated_catalog", where, "Catalog reports zero releases.")];
  if (baselineCount > 0 && (baselineCount - currentCount) / baselineCount > maxDropRatio) {
    const pct = Math.round(((baselineCount - currentCount) / baselineCount) * 100);
    return [fail("release_drop_exceeded", where, `Release count dropped ${pct}% (${baselineCount} -> ${currentCount}, limit ${Math.round(maxDropRatio * 100)}%).`)];
  }
  return [];
}

function matchingLiveEntries(manifestProvider: string, candidates: readonly NormalizedModelEntry[]): readonly NormalizedModelEntry[] {
  const mapped = MANIFEST_TO_CATALOG_PROVIDERS[manifestProvider.toLowerCase()];
  if (!mapped) return candidates;
  const preferred = candidates.filter((entry) => mapped.includes(entry.provider.toLowerCase()));
  return preferred.length > 0 ? preferred : candidates;
}

export function verifyModelCatalog(manifests: readonly BundledManifest[], feed: CatalogFeed | null, options: VerifyOptions): VerifyReport {
  const findings: CatalogFinding[] = [];
  const bundledMinVersions = new Map<string, Semver>();
  for (const manifest of manifests) {
    findings.push(...checkDuplicateSlugs(manifest.models, manifest.sourcePath, true), ...checkMinVersions(manifest.models, manifest.sourcePath));
    for (const model of manifest.models) {
      const parsed = model.minVersion ? parseStrictSemver(model.minVersion) : null;
      if (parsed) bundledMinVersions.set(model.canonicalSlug, parsed);
    }
  }
  if (!feed) return { ok: findings.every((f) => f.severity !== "error"), manifestsChecked: manifests.length, catalogModelsChecked: 0, findings };
  findings.push(
    ...checkFeedFreshness(feed, options.nowMs, options.maxFeedAgeMs ?? DEFAULT_MAX_FEED_AGE_MS, options.maxClockSkewMs ?? DEFAULT_MAX_CLOCK_SKEW_MS),
    ...checkDuplicateSlugs(feed.models, feed.source, false),
    ...checkMinVersions(feed.models, feed.source, bundledMinVersions),
  );
  const bySlug = new Map<string, NormalizedModelEntry[]>();
  for (const model of feed.models) {
    const list = bySlug.get(model.canonicalSlug) ?? [];
    list.push(model);
    bySlug.set(model.canonicalSlug, list);
  }
  const releaseCount = uniqueReleaseCount(feed.models);
  findings.push(...checkReleaseDrop(options.baselineReleaseCount ?? feed.baselineReleaseCount ?? 0, releaseCount, feed.source, options.maxReleaseDropRatio ?? MAX_RELEASE_DROP_RATIO));
  for (const manifest of manifests) {
    for (const bundled of manifest.models) {
      const candidates = bySlug.get(bundled.canonicalSlug);
      if (!candidates || bundled.stability !== "ga") continue;
      const scoped = matchingLiveEntries(manifest.provider, candidates);
      const drifted = scoped.find((live) => live.stability === "experimental");
      if (drifted) {
        findings.push(fail("stability_drift", `${manifest.sourcePath}#${bundled.slug}`, `Bundled GA model "${bundled.slug}" is marked experimental in live catalog "${feed.source}" (${drifted.provider}).`));
      }
    }
  }
  return { ok: findings.every((f) => f.severity !== "error"), manifestsChecked: manifests.length, catalogModelsChecked: releaseCount, findings };
}

export function discoverBundledManifestPaths(repoRoot: string): string[] {
  const cratesDir = NodePath.join(repoRoot, "crates");
  if (!NodeFS.existsSync(cratesDir)) return [];
  const results: string[] = [];
  for (const crateEntry of NodeFS.readdirSync(cratesDir, { withFileTypes: true })) {
    if (!crateEntry.isDirectory()) continue;
    const dataDir = NodePath.join(cratesDir, crateEntry.name, "data");
    if (!NodeFS.existsSync(dataDir)) continue;
    for (const fileEntry of NodeFS.readdirSync(dataDir, { withFileTypes: true })) {
      if (fileEntry.isFile() && /^model-manifest\.[^.]+\.json$/.test(fileEntry.name)) results.push(NodePath.join(dataDir, fileEntry.name));
    }
  }
  return results.sort();
}

function assertAllowedCatalogUrl(urlText: string): URL {
  const parsedUrl = new URL(urlText);
  const isLoopback = parsedUrl.hostname === "127.0.0.1" || parsedUrl.hostname === "localhost" || parsedUrl.hostname === "[::1]";
  if (parsedUrl.protocol !== "https:" && !(parsedUrl.protocol === "http:" && isLoopback)) {
    throw new Error(`Refusing non-HTTPS catalog URL: ${parsedUrl.origin}`);
  }
  return parsedUrl;
}

export async function fetchCatalogText(
  urlText: string,
  timeoutMs = DEFAULT_FETCH_TIMEOUT_MS,
): Promise<{ readonly text: string; readonly fetchedAt?: string }> {
  const parsedUrl = assertAllowedCatalogUrl(urlText);
  const response = await fetch(parsedUrl, { signal: AbortSignal.timeout(timeoutMs), headers: { accept: "application/json" } });
  if (response.url) assertAllowedCatalogUrl(response.url);
  if (!response.ok) throw new Error(`HTTP ${response.status} fetching ${parsedUrl.origin}${parsedUrl.pathname}`);
  const contentLength = Number(response.headers.get("content-length") ?? "0");
  if (Number.isFinite(contentLength) && contentLength > MAX_CATALOG_BYTES) throw new Error(`Catalog response exceeds ${MAX_CATALOG_BYTES} bytes.`);
  const buffer = Buffer.from(await response.arrayBuffer());
  if (buffer.byteLength > MAX_CATALOG_BYTES) throw new Error(`Catalog response exceeds ${MAX_CATALOG_BYTES} bytes.`);
  return {
    text: buffer.toString("utf8"),
    fetchedAt: response.headers.get("last-modified") ?? response.headers.get("date") ?? undefined,
  };
}

function parseCliArgs(argv: readonly string[]) {
  const manifests: string[] = [];
  let catalogFile: string | undefined, catalogUrl = DEFAULT_CATALOG_URL, baselineFile: string | undefined;
  let maxAgeHours: number | undefined, nowIso: string | undefined, manifestsOnly = false, json = false;
  const take = (flag: string, next: string | undefined): string => {
    if (!next || next.startsWith("--")) throw new Error(`Missing value for ${flag}`);
    return next;
  };
  for (let i = 0; i < argv.length; i += 1) {
    const [arg, next] = [argv[i], argv[i + 1]];
    if (arg === "--manifest") { manifests.push(take(arg, next)); i += 1; }
    else if (arg === "--catalog") { catalogFile = take(arg, next); i += 1; }
    else if (arg === "--url") { catalogUrl = take(arg, next); i += 1; }
    else if (arg === "--baseline") { baselineFile = take(arg, next); i += 1; }
    else if (arg === "--max-age-hours") {
      const parsed = Number(take(arg, next));
      if (!Number.isFinite(parsed) || parsed <= 0) throw new Error(`Invalid --max-age-hours: ${next}`);
      maxAgeHours = parsed; i += 1;
    } else if (arg === "--now") { nowIso = take(arg, next); i += 1; }
    else if (arg === "--manifests-only") manifestsOnly = true;
    else if (arg === "--json") json = true;
    else throw new Error(`Unknown argument: ${arg}`);
  }
  return { manifests, catalogFile, catalogUrl, baselineFile, maxAgeHours, nowIso, manifestsOnly, json };
}

export async function runCli(argv: readonly string[], repoRoot: string): Promise<VerifyReport> {
  const opts = parseCliArgs(argv);
  const manifestPaths = opts.manifests.length > 0 ? opts.manifests : discoverBundledManifestPaths(repoRoot);
  const findings: CatalogFinding[] = [], manifests: BundledManifest[] = [];
  if (manifestPaths.length === 0) findings.push(fail("malformed_manifest", repoRoot, "No bundled provider manifests discovered."));
  for (const path of manifestPaths) {
    const label = NodePath.relative(repoRoot, path) || path;
    try {
      const parsed = parseBundledManifest(JSON.parse(NodeFS.readFileSync(path, "utf8")) as unknown, label);
      findings.push(...parsed.findings);
      if (parsed.manifest) manifests.push(parsed.manifest);
    } catch (err) { findings.push(fail("malformed_manifest", label, err instanceof Error ? err.message : String(err))); }
  }
  let baselineReleaseCount: number | undefined;
  if (opts.baselineFile) {
    try {
      const parsedBase = parseCatalogFeed(NodeFS.readFileSync(opts.baselineFile, "utf8"), opts.baselineFile);
      findings.push(...parsedBase.findings);
      if (parsedBase.feed) baselineReleaseCount = uniqueReleaseCount(parsedBase.feed.models);
    } catch (err) { findings.push(fail("malformed_catalog", opts.baselineFile, err instanceof Error ? err.message : String(err))); }
  }
  let feed: CatalogFeed | null = null;
  if (!opts.manifestsOnly) {
    try {
      const loaded = opts.catalogFile ? { text: NodeFS.readFileSync(opts.catalogFile, "utf8") } : await fetchCatalogText(opts.catalogUrl);
      const parsedFeed = parseCatalogFeed(loaded.text, opts.catalogFile ?? opts.catalogUrl, loaded);
      findings.push(...parsedFeed.findings);
      feed = parsedFeed.feed;
    } catch (err) { findings.push(fail("fetch_failed", opts.catalogFile ?? opts.catalogUrl, err instanceof Error ? err.message : String(err))); }
  }
  const nowMs = opts.nowIso ? parseStrictTimestampMs(opts.nowIso) : Date.now();
  if (nowMs === null) throw new Error(`Invalid --now timestamp: ${opts.nowIso}`);
  const maxFeedAgeMs = opts.maxAgeHours !== undefined ? opts.maxAgeHours * 3_600_000 : DEFAULT_MAX_FEED_AGE_MS;
  const report = verifyModelCatalog(manifests, feed, { nowMs, maxFeedAgeMs, baselineReleaseCount });
  const allFindings = [...findings, ...report.findings];
  return { ok: allFindings.every((f) => f.severity !== "error"), manifestsChecked: report.manifestsChecked, catalogModelsChecked: report.catalogModelsChecked, findings: allFindings };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const repoRoot = NodePath.resolve(fileURLToPath(new URL(".", import.meta.url)), "..");
  runCli(process.argv.slice(2), repoRoot).then((report) => {
    if (process.argv.includes("--json")) console.log(JSON.stringify(report, null, 2));
    else {
      for (const f of report.findings) console.error(`[${f.severity.toUpperCase()}] ${f.code} (${f.where}): ${f.message}`);
      console.log(`check-model-catalogs: ${report.ok ? "ok" : "FAILED"} (${report.manifestsChecked} manifest(s), ${report.catalogModelsChecked} catalog model(s), ${report.findings.length} finding(s))`);
    }
    if (!report.ok) process.exitCode = 1;
  }).catch((err) => { console.error(`check-model-catalogs failed: ${err instanceof Error ? err.message : String(err)}`); process.exitCode = 1; });
}
