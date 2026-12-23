#!/usr/bin/env node
/**
 * Mirrors a published GOAT 2 release from the canonical distribution repository
 * (`goat-si/goat2-releases`) to the public repository (`goat-si/goat`) with a
 * clean, human-readable title, desktop installer download table, categorized
 * changelog, and verification link.
 *
 * Never modifies `source-repo` (`goat-si/goat2-releases`). Standalone Node 26
 * native TypeScript with zero external dependencies.
 */
import * as NodeFS from "node:fs";
import * as NodeProcess from "node:process";
import { compareSemverVersions, type ReleaseChannel } from "./publish-release.ts";
import {
  MAX_CHANGELOG_ITEMS,
  classifyChangelogCommits,
  escapeMarkdownText,
  formatPublicReleaseTitle,
  formatSizeMiB,
  renderDownloadsSection,
  renderPublicReleaseBody,
  selectDesktopDownloads,
  type ClassifiedChangelog,
  type CompareCommit,
  type DesktopDownloadRow,
  type ReleaseStage,
  type SourceReleaseAsset,
} from "./mirror-public-release-format.ts";

export {
  MAX_CHANGELOG_ITEMS,
  classifyChangelogCommits,
  escapeMarkdownText,
  formatPublicReleaseTitle,
  formatSizeMiB,
  renderDownloadsSection,
  renderPublicReleaseBody,
  selectDesktopDownloads,
  type ClassifiedChangelog,
  type CompareCommit,
  type DesktopDownloadRow,
  type ReleaseStage,
  type SourceReleaseAsset,
};

export type MirrorOutcome = "created" | "updated" | "dry-run";

export interface SourceRelease {
  readonly id: number;
  readonly tag_name: string;
  readonly name?: string | null;
  readonly draft: boolean;
  readonly prerelease: boolean;
  readonly html_url?: string;
  readonly assets: readonly SourceReleaseAsset[];
}

export interface TargetRelease {
  readonly id: number;
  readonly tag_name: string;
  readonly name?: string | null;
  readonly body?: string | null;
  readonly draft: boolean;
  readonly prerelease: boolean;
  readonly html_url?: string;
}

export interface MirrorGitHubClient {
  getSourceReleaseByTag(sourceRepo: string, tag: string): Promise<SourceRelease | null>;
  getSourceLatestRelease?(sourceRepo: string): Promise<SourceRelease | null>;
  resolveTargetTagSha?(targetRepo: string, tag: string): Promise<string | null>;
  listTargetReleases(targetRepo: string): Promise<readonly TargetRelease[]>;
  getTargetReleaseByTag(targetRepo: string, tag: string): Promise<TargetRelease | null>;
  compareTargetCommits(targetRepo: string, baseTag: string, headSha: string): Promise<readonly CompareCommit[] | null>;
  listRecentTargetCommits?(targetRepo: string, headSha: string, limit: number): Promise<readonly CompareCommit[]>;
  createTargetRelease(
    targetRepo: string,
    input: {
      readonly tag: string;
      readonly targetCommitish?: string;
      readonly name: string;
      readonly body: string;
      readonly prerelease: boolean;
      readonly makeLatest: "false" | "true";
    },
  ): Promise<TargetRelease>;
  updateTargetRelease(
    targetRepo: string,
    releaseId: number,
    input: {
      readonly tag: string;
      readonly name: string;
      readonly body: string;
      readonly prerelease: boolean;
      readonly makeLatest: "false" | "true";
    },
  ): Promise<TargetRelease>;
}

export interface MirrorCliOptions {
  readonly sourceRepo: string;
  readonly targetRepo: string;
  readonly tag: string;
  readonly version: string;
  readonly channel: ReleaseChannel;
  readonly sha?: string;
  readonly stage?: ReleaseStage;
  readonly dryRun: boolean;
}

export interface MirrorResult {
  readonly outcome: MirrorOutcome;
  readonly releaseUrl: string;
  readonly title: string;
  readonly body: string;
  readonly prerelease: boolean;
  readonly makeLatest: "false" | "true";
  readonly previousTag: string | null;
  readonly downloadCount: number;
  readonly existingReleaseId?: number;
}

export interface MirrorClientOptions {
  readonly token: string;
  readonly fetch?: typeof globalThis.fetch;
  readonly sleep?: (ms: number) => Promise<void>;
  readonly retries?: number;
  readonly maxBackoffMs?: number;
}

export class MirrorPublicReleaseError extends Error {
  readonly status?: number;
  constructor(message: string, status?: number) {
    super(message);
    this.name = "MirrorPublicReleaseError";
    if (status !== undefined) this.status = status;
  }
}

const REPO_PATTERN = /^[\w.-]+\/[\w.-]+$/;
const SHA40_PATTERN = /^[0-9a-f]{40}$/;
const NIGHTLY_VERSION_PATTERN =
  /^(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)-nightly\.(?:\d{8}\.)?(?:0|[1-9]\d*)$/;
const STABLE_OR_RC_VERSION_PATTERN =
  /^(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)(?:-rc\.(?:0|[1-9]\d*))?$/;
const GITHUB_API_HOST = "api.github.com";
const GITHUB_API_VERSION = "2022-11-28";
const DEFAULT_REQUEST_TIMEOUT_MS = 30_000;
const MAX_RELEASE_LIST_PAGES = 20;
const MAX_COMPARE_PAGES = 4;
const COMPARE_PAGE_SIZE = 250;

export function isRcRelease(channel: ReleaseChannel, version: string, stage?: ReleaseStage): boolean {
  return channel === "stable" && (stage === "rc" || /-rc\.\d+$/.test(version));
}

export function validateMirrorOptions(options: MirrorCliOptions): void {
  if (!REPO_PATTERN.test(options.sourceRepo)) {
    throw new MirrorPublicReleaseError("--source-repo must be owner/repository.");
  }
  if (!REPO_PATTERN.test(options.targetRepo)) {
    throw new MirrorPublicReleaseError("--target-repo must be owner/repository.");
  }
  if (options.sourceRepo.toLowerCase() === options.targetRepo.toLowerCase()) {
    throw new MirrorPublicReleaseError(
      "--target-repo must differ from --source-repo so canonical release artifacts are never modified.",
    );
  }
  if (options.channel !== "nightly" && options.channel !== "stable") {
    throw new MirrorPublicReleaseError("--channel must be nightly or stable.");
  }
  if (options.stage !== undefined && options.stage !== "rc" && options.stage !== "stable") {
    throw new MirrorPublicReleaseError(`--stage must be rc or stable (got "${String(options.stage)}").`);
  }
  if (options.stage === "rc" && options.channel !== "stable") {
    throw new MirrorPublicReleaseError("--stage rc is only valid with --channel stable.");
  }
  if (options.sha !== undefined && !SHA40_PATTERN.test(options.sha)) {
    throw new MirrorPublicReleaseError("--sha must be a 40-character lowercase hex commit SHA.");
  }
  const versionOk =
    options.channel === "nightly"
      ? NIGHTLY_VERSION_PATTERN.test(options.version)
      : STABLE_OR_RC_VERSION_PATTERN.test(options.version);
  if (!versionOk) {
    throw new MirrorPublicReleaseError(
      `--version "${options.version}" is not a valid ${options.channel} semver.`,
    );
  }
  const expectedTag = `goat2-v${options.version}`;
  if (options.tag !== expectedTag) {
    throw new MirrorPublicReleaseError(`--tag must match "${expectedTag}" (got "${options.tag}").`);
  }
}

export function findPreviousPublicTag(input: {
  readonly releases: readonly TargetRelease[];
  readonly channel: ReleaseChannel;
  readonly currentVersion: string;
  readonly currentTag: string;
}): string | null {
  const { releases, channel, currentVersion, currentTag } = input;
  let best: { readonly tag: string; readonly version: string } | null = null;
  for (const release of releases) {
    if (release.draft) continue;
    if (release.tag_name === currentTag) continue;
    if (!release.tag_name.startsWith("goat2-v")) continue;
    const version = release.tag_name.slice("goat2-v".length);
    const validForChannel =
      channel === "nightly"
        ? NIGHTLY_VERSION_PATTERN.test(version)
        : !release.prerelease && STABLE_OR_RC_VERSION_PATTERN.test(version) && !/-rc\.\d+$/.test(version);
    if (!validForChannel) continue;
    if (compareSemverVersions(version, currentVersion) >= 0) continue;
    if (best === null || compareSemverVersions(version, best.version) > 0) {
      best = { tag: release.tag_name, version };
    }
  }
  return best?.tag ?? null;
}

export function hasNewerPublishedStable(
  releases: readonly TargetRelease[],
  candidateVersion: string,
  candidateTag: string,
): boolean {
  for (const release of releases) {
    if (release.draft || release.prerelease) continue;
    if (release.tag_name === candidateTag) continue;
    if (!release.tag_name.startsWith("goat2-v")) continue;
    const version = release.tag_name.slice("goat2-v".length);
    if (!STABLE_OR_RC_VERSION_PATTERN.test(version) || /-rc\.\d+$/.test(version)) continue;
    if (compareSemverVersions(version, candidateVersion) > 0) return true;
  }
  return false;
}

export async function mirrorPublicRelease(input: {
  readonly options: MirrorCliOptions;
  readonly client: MirrorGitHubClient;
}): Promise<MirrorResult> {
  const { options, client } = input;
  validateMirrorOptions(options);

  const sourceRelease = await client.getSourceReleaseByTag(options.sourceRepo, options.tag);
  if (!sourceRelease || sourceRelease.draft) {
    throw new MirrorPublicReleaseError(
      `Published source release "${options.tag}" was not found in ${options.sourceRepo}.`,
    );
  }

  const headRef =
    options.sha ??
    (client.resolveTargetTagSha ? await client.resolveTargetTagSha(options.targetRepo, options.tag) : null) ??
    options.tag;

  const downloads = selectDesktopDownloads(sourceRelease.assets, options.sourceRepo);
  const targetReleases = await client.listTargetReleases(options.targetRepo);
  const previousTag = findPreviousPublicTag({
    releases: targetReleases,
    channel: options.channel,
    currentVersion: options.version,
    currentTag: options.tag,
  });

  let commits: readonly CompareCommit[] = [];
  if (previousTag !== null) {
    const compared = await client.compareTargetCommits(options.targetRepo, previousTag, headRef);
    if (compared !== null) {
      commits = compared;
    }
  } else if (client.listRecentTargetCommits) {
    commits = await client.listRecentTargetCommits(options.targetRepo, headRef, 30);
  }

  const changelog = classifyChangelogCommits(commits, MAX_CHANGELOG_ITEMS);
  const effectivePrerelease =
    sourceRelease.prerelease ||
    options.channel === "nightly" ||
    isRcRelease(options.channel, options.version, options.stage);

  const title = formatPublicReleaseTitle({
    channel: options.channel,
    version: options.version,
    sourcePrerelease: sourceRelease.prerelease,
    ...(options.stage !== undefined ? { stage: options.stage } : {}),
  });
  const body = renderPublicReleaseBody({
    sourceRepo: options.sourceRepo,
    targetRepo: options.targetRepo,
    tag: options.tag,
    downloads,
    changelog,
    previousTag,
  });

  let makeLatest: "false" | "true" = "false";
  if (!effectivePrerelease) {
    const sourceLatest = client.getSourceLatestRelease
      ? await client.getSourceLatestRelease(options.sourceRepo)
      : null;
    if (sourceLatest !== null) {
      makeLatest = sourceLatest.tag_name === options.tag ? "true" : "false";
    } else {
      makeLatest = hasNewerPublishedStable(targetReleases, options.version, options.tag)
        ? "false"
        : "true";
    }
  }

  let existing = targetReleases.find((release) => release.tag_name === options.tag) ?? null;
  if (!existing) {
    existing = await client.getTargetReleaseByTag(options.targetRepo, options.tag);
  }

  const fallbackUrl = `https://github.com/${options.targetRepo}/releases/tag/${encodeURIComponent(options.tag)}`;
  if (options.dryRun) {
    return {
      outcome: "dry-run",
      releaseUrl: existing?.html_url ?? fallbackUrl,
      title,
      body,
      prerelease: effectivePrerelease,
      makeLatest,
      previousTag,
      downloadCount: downloads.length,
      ...(existing !== null ? { existingReleaseId: existing.id } : {}),
    };
  }

  if (existing !== null) {
    const updated = await client.updateTargetRelease(options.targetRepo, existing.id, {
      tag: options.tag,
      name: title,
      body,
      prerelease: effectivePrerelease,
      makeLatest,
    });
    return {
      outcome: "updated",
      releaseUrl: updated.html_url ?? existing.html_url ?? fallbackUrl,
      title,
      body,
      prerelease: effectivePrerelease,
      makeLatest,
      previousTag,
      downloadCount: downloads.length,
      existingReleaseId: updated.id,
    };
  }

  try {
    const created = await client.createTargetRelease(options.targetRepo, {
      tag: options.tag,
      ...(options.sha !== undefined ? { targetCommitish: options.sha } : {}),
      name: title,
      body,
      prerelease: effectivePrerelease,
      makeLatest,
    });
    return {
      outcome: "created",
      releaseUrl: created.html_url ?? fallbackUrl,
      title,
      body,
      prerelease: effectivePrerelease,
      makeLatest,
      previousTag,
      downloadCount: downloads.length,
    };
  } catch (error) {
    // Handle lost-response create retries or concurrent creation idempotently: re-lookup on HTTP 422.
    if (error instanceof MirrorPublicReleaseError && error.status === 422) {
      const raced =
        (await client.getTargetReleaseByTag(options.targetRepo, options.tag)) ??
        (await client.listTargetReleases(options.targetRepo)).find((r) => r.tag_name === options.tag) ??
        null;
      if (raced !== null) {
        const updated = await client.updateTargetRelease(options.targetRepo, raced.id, {
          tag: options.tag,
          name: title,
          body,
          prerelease: effectivePrerelease,
          makeLatest,
        });
        return {
          outcome: "updated",
          releaseUrl: updated.html_url ?? raced.html_url ?? fallbackUrl,
          title,
          body,
          prerelease: effectivePrerelease,
          makeLatest,
          previousTag,
          downloadCount: downloads.length,
          existingReleaseId: updated.id,
        };
      }
    }
    throw error;
  }
}

function assertAllowedGitHubApiUrl(rawUrl: string): URL {
  const parsed = new URL(rawUrl);
  if (parsed.protocol !== "https:" || parsed.hostname !== GITHUB_API_HOST) {
    throw new MirrorPublicReleaseError(`Refusing unexpected GitHub API URL: ${parsed.origin}`);
  }
  return parsed;
}

function parseRetryAfterMs(headerValue: string | null): number | null {
  if (!headerValue) return null;
  const seconds = Number.parseInt(headerValue.trim(), 10);
  if (Number.isFinite(seconds) && seconds >= 0) return seconds * 1000;
  const dateMs = Date.parse(headerValue);
  if (Number.isFinite(dateMs)) return Math.max(0, dateMs - Date.now());
  return null;
}

function redactToken(text: string, token: string): string {
  const trimmed = token.trim();
  if (!trimmed) return text;
  return text.replaceAll(trimmed, "[REDACTED]");
}

export function createMirrorGitHubClient(options: MirrorClientOptions): MirrorGitHubClient {
  const fetchImpl = options.fetch ?? globalThis.fetch;
  const sleep = options.sleep ?? ((ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms)));
  const retries = options.retries ?? 3;
  const maxBackoffMs = options.maxBackoffMs ?? 15_000;

  async function requestJson<T>(
    method: "GET" | "POST" | "PATCH",
    path: string,
    body?: unknown,
    allow404 = false,
  ): Promise<T | null> {
    const url = assertAllowedGitHubApiUrl(`https://${GITHUB_API_HOST}${path}`);
    const headers: Record<string, string> = {
      Accept: "application/vnd.github+json",
      "X-GitHub-Api-Version": GITHUB_API_VERSION,
      "User-Agent": "goat2-mirror-public-release",
    };
    if (options.token.trim().length > 0) {
      headers.Authorization = `Bearer ${options.token.trim()}`;
    }
    if (body !== undefined) {
      headers["Content-Type"] = "application/json";
    }

    let lastError: unknown;
    for (let attempt = 1; attempt <= retries; attempt += 1) {
      try {
        const response = await fetchImpl(url, {
          method,
          headers,
          ...(body !== undefined ? { body: JSON.stringify(body) } : {}),
          signal: AbortSignal.timeout(DEFAULT_REQUEST_TIMEOUT_MS),
        });
        if (allow404 && response.status === 404) return null;
        if (response.ok) {
          return (await response.json()) as T;
        }
        const retryable = response.status === 429 || response.status >= 500;
        const text = redactToken(await response.text().catch(() => ""), options.token);
        const error = new MirrorPublicReleaseError(
          `GitHub API ${method} ${path} failed (${response.status}): ${text.slice(0, 300)}`,
          response.status,
        );
        if (!retryable || attempt === retries) throw error;
        const retryAfter = parseRetryAfterMs(response.headers.get("retry-after"));
        const delayMs = Math.min(maxBackoffMs, retryAfter ?? 1000 * 2 ** (attempt - 1));
        await sleep(delayMs);
        lastError = error;
      } catch (error) {
        if (error instanceof MirrorPublicReleaseError && error.status !== undefined && error.status < 500 && error.status !== 429) {
          throw error;
        }
        lastError = error;
        if (attempt === retries) break;
        const delayMs = Math.min(maxBackoffMs, 1000 * 2 ** (attempt - 1));
        await sleep(delayMs);
      }
    }
    if (lastError instanceof MirrorPublicReleaseError) throw lastError;
    const safeMsg = redactToken(
      lastError instanceof Error ? lastError.message : String(lastError),
      options.token,
    );
    throw new MirrorPublicReleaseError(`GitHub API ${method} ${path} failed: ${safeMsg}`);
  }

  return {
    async getSourceReleaseByTag(sourceRepo, tag) {
      return requestJson<SourceRelease>(
        "GET",
        `/repos/${sourceRepo}/releases/tags/${encodeURIComponent(tag)}`,
        undefined,
        true,
      );
    },
    async getSourceLatestRelease(sourceRepo) {
      return requestJson<SourceRelease>("GET", `/repos/${sourceRepo}/releases/latest`, undefined, true);
    },
    async resolveTargetTagSha(targetRepo, tag) {
      const ref = await requestJson<{ readonly object?: { readonly type?: string; readonly sha?: string } }>(
        "GET",
        `/repos/${targetRepo}/git/ref/tags/${encodeURIComponent(tag)}`,
        undefined,
        true,
      );
      const objType = ref?.object?.type;
      const objSha = ref?.object?.sha;
      if (!objSha) return null;
      if (objType === "commit") return objSha;
      if (objType === "tag") {
        const tagObj = await requestJson<{ readonly object?: { readonly type?: string; readonly sha?: string } }>(
          "GET",
          `/repos/${targetRepo}/git/tags/${encodeURIComponent(objSha)}`,
          undefined,
          true,
        );
        return tagObj?.object?.type === "commit" ? (tagObj.object.sha ?? null) : null;
      }
      return null;
    },
    async listTargetReleases(targetRepo) {
      const all: TargetRelease[] = [];
      for (let page = 1; page <= MAX_RELEASE_LIST_PAGES; page += 1) {
        const batch = await requestJson<TargetRelease[]>(
          "GET",
          `/repos/${targetRepo}/releases?per_page=100&page=${page}`,
        );
        if (!batch || batch.length === 0) break;
        all.push(...batch);
        if (batch.length < 100) break;
      }
      return all;
    },
    async getTargetReleaseByTag(targetRepo, tag) {
      return requestJson<TargetRelease>(
        "GET",
        `/repos/${targetRepo}/releases/tags/${encodeURIComponent(tag)}`,
        undefined,
        true,
      );
    },
    async compareTargetCommits(targetRepo, baseTag, headSha) {
      const all: CompareCommit[] = [];
      for (let page = 1; page <= MAX_COMPARE_PAGES; page += 1) {
        const data = await requestJson<{
          readonly commits?: readonly { readonly sha?: string; readonly commit?: { readonly message?: string } }[];
        }>(
          "GET",
          `/repos/${targetRepo}/compare/${encodeURIComponent(baseTag)}...${encodeURIComponent(headSha)}?per_page=${COMPARE_PAGE_SIZE}&page=${page}`,
          undefined,
          true,
        );
        if (!data) return page === 1 ? null : all.reverse();
        const batch = data.commits ?? [];
        for (const item of batch) {
          all.push({
            ...(item.sha ? { sha: item.sha } : {}),
            message: item.commit?.message ?? "",
          });
        }
        if (batch.length < COMPARE_PAGE_SIZE) break;
      }
      // GitHub Compare API returns commits oldest-first; reverse so newest changes appear first.
      return all.reverse();
    },
    async listRecentTargetCommits(targetRepo, headSha, limit) {
      const clamped = Math.max(1, Math.min(100, limit));
      const data = await requestJson<
        readonly { readonly sha?: string; readonly commit?: { readonly message?: string } }[]
      >("GET", `/repos/${targetRepo}/commits?sha=${encodeURIComponent(headSha)}&per_page=${clamped}`, undefined, true);
      if (!data) return [];
      return data.map((item) => ({
        ...(item.sha ? { sha: item.sha } : {}),
        message: item.commit?.message ?? "",
      }));
    },
    async createTargetRelease(targetRepo, input) {
      const created = await requestJson<TargetRelease>("POST", `/repos/${targetRepo}/releases`, {
        tag_name: input.tag,
        ...(input.targetCommitish !== undefined ? { target_commitish: input.targetCommitish } : {}),
        name: input.name,
        body: input.body,
        draft: false,
        prerelease: input.prerelease,
        make_latest: input.makeLatest,
      });
      if (!created) throw new MirrorPublicReleaseError(`Empty response creating release ${input.tag}.`);
      return created;
    },
    async updateTargetRelease(targetRepo, releaseId, input) {
      const updated = await requestJson<TargetRelease>(
        "PATCH",
        `/repos/${targetRepo}/releases/${releaseId}`,
        {
          tag_name: input.tag,
          name: input.name,
          body: input.body,
          draft: false,
          prerelease: input.prerelease,
          make_latest: input.makeLatest,
        },
      );
      if (!updated) throw new MirrorPublicReleaseError(`Empty response updating release ${input.tag}.`);
      return updated;
    },
  };
}

export function parseMirrorCliArgs(argv: readonly string[]): MirrorCliOptions {
  let sourceRepo = "";
  let targetRepo = "";
  let tag = "";
  let version = "";
  let channel = "";
  let sha: string | undefined;
  let stage: ReleaseStage | undefined;
  let dryRun = false;

  const takeValue = (flag: string, index: number): string => {
    const value = argv[index + 1];
    if (value === undefined || value.startsWith("--")) {
      throw new MirrorPublicReleaseError(`${flag} requires a value.`);
    }
    return value;
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--source-repo") { sourceRepo = takeValue(arg, i); i += 1; }
    else if (arg === "--target-repo") { targetRepo = takeValue(arg, i); i += 1; }
    else if (arg === "--tag") { tag = takeValue(arg, i); i += 1; }
    else if (arg === "--version") { version = takeValue(arg, i); i += 1; }
    else if (arg === "--channel") { channel = takeValue(arg, i); i += 1; }
    else if (arg === "--sha") { sha = takeValue(arg, i); i += 1; }
    else if (arg === "--stage") {
      const value = takeValue(arg, i);
      if (value !== "rc" && value !== "stable") {
        throw new MirrorPublicReleaseError("--stage must be rc or stable.");
      }
      stage = value;
      i += 1;
    } else if (arg === "--dry-run") { dryRun = true; }
    else { throw new MirrorPublicReleaseError(`Unknown argument: ${String(arg)}`); }
  }

  if (channel !== "nightly" && channel !== "stable") {
    throw new MirrorPublicReleaseError("--channel must be nightly or stable.");
  }

  const parsed: MirrorCliOptions = {
    sourceRepo,
    targetRepo,
    tag,
    version,
    channel,
    dryRun,
    ...(sha !== undefined ? { sha } : {}),
    ...(stage !== undefined ? { stage } : {}),
  };
  validateMirrorOptions(parsed);
  return parsed;
}

export function writeMirrorOutputs(
  result: MirrorResult,
  env: NodeJS.ProcessEnv = NodeProcess.env,
): void {
  const lines = [`mirror_release_url=${result.releaseUrl}`, `mirror_outcome=${result.outcome}`];
  for (const line of lines) NodeProcess.stdout.write(`${line}\n`);
  const outputPath = env.GITHUB_OUTPUT?.trim();
  if (outputPath) NodeFS.appendFileSync(outputPath, `${lines.join("\n")}\n`, "utf8");
}

async function runCli(): Promise<void> {
  const options = parseMirrorCliArgs(NodeProcess.argv.slice(2));
  const token = (NodeProcess.env.GITHUB_TOKEN ?? NodeProcess.env.GH_TOKEN ?? "").trim();
  if (!options.dryRun && token.length === 0) {
    throw new MirrorPublicReleaseError("GITHUB_TOKEN is required unless --dry-run is set.");
  }
  const client = createMirrorGitHubClient({ token });
  const result = await mirrorPublicRelease({ options, client });
  writeMirrorOutputs(result);
}

if (import.meta.main) {
  runCli().catch((error: unknown) => {
    const message = error instanceof Error ? error.message : String(error);
    NodeProcess.stderr.write(`mirror-public-release: ${message}\n`);
    NodeProcess.exit(1);
  });
}
