/**
 * Pure formatting and changelog classification helpers for `mirror-public-release.ts`.
 * Standalone Node 26 native TypeScript with zero external dependencies.
 */
import type { ReleaseChannel } from "./publish-release.ts";

export type ReleaseStage = "rc" | "stable";

export interface SourceReleaseAsset {
  readonly name: string;
  readonly size: number;
  readonly browser_download_url: string;
}

export interface CompareCommit {
  readonly sha?: string;
  readonly message: string;
}

export interface DesktopDownloadRow {
  readonly platform: string;
  readonly name: string;
  readonly url: string;
  readonly sizeBytes: number;
  readonly sizeLabel: string;
}

export interface ClassifiedChangelog {
  readonly features: readonly string[];
  readonly fixes: readonly string[];
  readonly other: readonly string[];
  readonly totalShown: number;
  readonly totalFiltered: number;
}

export const MAX_CHANGELOG_ITEMS = 20;
const CHANGELOG_SECTION_QUOTAS = { features: 10, fixes: 7, other: 3 } as const;
const NIGHTLY_DATE_BUILD_PATTERN = /-nightly\.(\d{4})(\d{2})(\d{2})\.(\d+)$/;

const DESKTOP_INSTALLER_SLOTS: readonly {
  readonly platform: string;
  readonly pattern: RegExp;
}[] = [
  { platform: "macOS (Apple Silicon)", pattern: /^GOAT-2-.*-darwin-arm64\.dmg$/ },
  { platform: "macOS (Intel)", pattern: /^GOAT-2-.*-darwin-x64\.dmg$/ },
  { platform: "Windows (x64)", pattern: /^GOAT-2-.*-win-x64(?:-setup)?\.exe$/ },
  { platform: "Windows (ARM64)", pattern: /^GOAT-2-.*-win-arm64(?:-setup)?\.exe$/ },
  { platform: "Linux (x64)", pattern: /^GOAT-2-.*-linux-x64\.tar\.gz$/ },
  { platform: "Linux (ARM64)", pattern: /^GOAT-2-.*-linux-arm64\.tar\.gz$/ },
];

const MERGE_SUBJECT_PATTERN = /^Merge (?:pull request|branch|remote-tracking branch|tag)\b/i;
const NOISE_PREFIX_PATTERN =
  /^(?:chore|ci|build|style|tests?|release|wip|deps|bump)(?:\([^)]*\))?!?\s*:/i;
const FIXUP_PREFIX_PATTERN = /^(?:fixup|squash|amend)!\s*/i;
const BUMP_SUBJECT_PATTERN = /^(?:bump|pin)\s+\S+/i;
const FEATURE_PREFIX_PATTERN = /^feat(?:\(([^)]+)\))?!?\s*:\s*(.+)$/i;
const FIX_PREFIX_PATTERN = /^(?:fix|hotfix)(?:\(([^)]+)\))?!?\s*:\s*(.+)$/i;
const OTHER_CONVENTIONAL_PATTERN =
  /^(?:perf|refactor|security|docs?|ui|ux|a11y|i18n|revert)(?:\(([^)]+)\))?!?\s*:\s*(.+)$/i;
const PR_SUFFIX_PATTERN = /\(#(\d+)\)$/;
const MENTION_PATTERN = /(^|[\s([{"',;:])(@[A-Za-z0-9][A-Za-z0-9_.-]*(?:\/[A-Za-z0-9_.-]+)?)/g;

export function formatPublicReleaseTitle(input: {
  readonly channel: ReleaseChannel;
  readonly version: string;
  readonly stage?: ReleaseStage;
  readonly sourcePrerelease?: boolean;
}): string {
  if (input.channel === "nightly") {
    const match = NIGHTLY_DATE_BUILD_PATTERN.exec(input.version);
    if (match) {
      const [, year, month, day, build] = match;
      return `GOAT 2 Nightly · ${year}.${month}.${day}.${build}`;
    }
    return `GOAT 2 Nightly · ${input.version}`;
  }
  if (input.stage === "rc" && !/-rc\.\d+$/.test(input.version)) {
    return `GOAT 2 v${input.version} (RC)`;
  }
  return `GOAT 2 v${input.version}`;
}

export function formatSizeMiB(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "—";
  const mib = bytes / (1024 * 1024);
  return `${mib.toFixed(1)} MiB`;
}

function isSafeSourceDownloadUrl(url: string, sourceRepo: string): boolean {
  if (!url || /[\s()[\]<>]/.test(url)) return false;
  const expectedPrefix = `https://github.com/${sourceRepo}/releases/download/`;
  return url.startsWith(expectedPrefix);
}

function sanitizeInlineCode(value: string): string {
  return value.replace(/[\r\n`|]/g, " ").trim();
}

export function selectDesktopDownloads(
  assets: readonly SourceReleaseAsset[],
  sourceRepo: string,
): readonly DesktopDownloadRow[] {
  const rows: DesktopDownloadRow[] = [];
  const used = new Set<string>();
  for (const slot of DESKTOP_INSTALLER_SLOTS) {
    const match = assets.find(
      (asset) =>
        !used.has(asset.name) &&
        slot.pattern.test(asset.name) &&
        isSafeSourceDownloadUrl(asset.browser_download_url, sourceRepo),
    );
    if (!match) continue;
    used.add(match.name);
    rows.push({
      platform: slot.platform,
      name: sanitizeInlineCode(match.name),
      url: match.browser_download_url,
      sizeBytes: match.size,
      sizeLabel: formatSizeMiB(match.size),
    });
  }
  return rows;
}

export function renderDownloadsSection(
  rows: readonly DesktopDownloadRow[],
  sourceRepo: string,
  tag: string,
): string {
  if (rows.length === 0) {
    return [
      "## Downloads",
      "",
      `Download installers from [\`${sourceRepo}\` (${tag})](https://github.com/${sourceRepo}/releases/tag/${encodeURIComponent(tag)}).`,
    ].join("\n");
  }
  const lines = [
    "## Downloads",
    "",
    "| Platform | Installer | Size |",
    "| --- | --- | ---: |",
  ];
  for (const row of rows) {
    lines.push(`| ${row.platform} | [\`${row.name}\`](${row.url}) | ${row.sizeLabel} |`);
  }
  return lines.join("\n");
}

export function escapeMarkdownText(raw: string): string {
  const escaped = raw
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll("[", "\\[")
    .replaceAll("]", "\\]")
    .replaceAll("`", "\\`");
  return escaped.replace(MENTION_PATTERN, "$1`$2`");
}

function sanitizeScope(scope: string | undefined): string {
  if (!scope) return "";
  return scope
    .replace(/[*_`[\]<>@\\|]/g, "")
    .replace(/\s+/g, " ")
    .trim();
}

function formatScopeSummary(scope: string | undefined, summary: string): string {
  const cleanSummary = escapeMarkdownText(summary.trim());
  const cleanScope = sanitizeScope(scope);
  if (cleanScope.length > 0) {
    return `**${cleanScope}**: ${cleanSummary}`;
  }
  return cleanSummary;
}

function sanitizeCommitSubject(rawMessage: string): string {
  const firstLine = rawMessage.split(/\r?\n/, 1)[0] ?? "";
  return firstLine
    .replace(/\s+/g, " ")
    .replace(/\s*\([0-9a-f]{7,40}\)$/i, "")
    .trim();
}

function allocateSectionSlots(
  counts: { readonly features: number; readonly fixes: number; readonly other: number },
  cap: number,
): { readonly features: number; readonly fixes: number; readonly other: number } {
  const total = counts.features + counts.fixes + counts.other;
  if (total <= cap) return counts;
  if (cap <= 0) return { features: 0, fixes: 0, other: 0 };

  const quotaSum =
    CHANGELOG_SECTION_QUOTAS.features +
    CHANGELOG_SECTION_QUOTAS.fixes +
    CHANGELOG_SECTION_QUOTAS.other;
  const scale = cap / quotaSum;
  let takeFeatures = Math.min(counts.features, Math.floor(CHANGELOG_SECTION_QUOTAS.features * scale));
  let takeFixes = Math.min(counts.fixes, Math.floor(CHANGELOG_SECTION_QUOTAS.fixes * scale));
  let takeOther = Math.min(counts.other, Math.floor(CHANGELOG_SECTION_QUOTAS.other * scale));

  if (cap >= 3) {
    if (counts.features > 0 && takeFeatures === 0) takeFeatures = 1;
    if (counts.fixes > 0 && takeFixes === 0) takeFixes = 1;
    if (counts.other > 0 && takeOther === 0) takeOther = 1;
  }

  let remaining = cap - (takeFeatures + takeFixes + takeOther);
  if (remaining > 0 && counts.features > takeFeatures) {
    const add = Math.min(remaining, counts.features - takeFeatures);
    takeFeatures += add;
    remaining -= add;
  }
  if (remaining > 0 && counts.fixes > takeFixes) {
    const add = Math.min(remaining, counts.fixes - takeFixes);
    takeFixes += add;
    remaining -= add;
  }
  if (remaining > 0 && counts.other > takeOther) {
    const add = Math.min(remaining, counts.other - takeOther);
    takeOther += add;
    remaining -= add;
  }

  return { features: takeFeatures, fixes: takeFixes, other: takeOther };
}

export function classifyChangelogCommits(
  commits: readonly CompareCommit[],
  maxItems: number = MAX_CHANGELOG_ITEMS,
): ClassifiedChangelog {
  const features: string[] = [];
  const fixes: string[] = [];
  const other: string[] = [];
  const seenKeys = new Set<string>();
  const seenPrs = new Set<string>();

  for (const commit of commits) {
    const subject = sanitizeCommitSubject(commit.message);
    if (!subject) continue;
    if (MERGE_SUBJECT_PATTERN.test(subject)) continue;
    if (FIXUP_PREFIX_PATTERN.test(subject)) continue;
    if (NOISE_PREFIX_PATTERN.test(subject)) continue;
    if (BUMP_SUBJECT_PATTERN.test(subject)) continue;

    let bucket: "features" | "fixes" | "other" = "other";
    let formatted = escapeMarkdownText(subject);

    const featMatch = FEATURE_PREFIX_PATTERN.exec(subject);
    if (featMatch) {
      bucket = "features";
      formatted = formatScopeSummary(featMatch[1], featMatch[2] ?? "");
    } else {
      const fixMatch = FIX_PREFIX_PATTERN.exec(subject);
      if (fixMatch) {
        bucket = "fixes";
        formatted = formatScopeSummary(fixMatch[1], fixMatch[2] ?? "");
      } else {
        const otherMatch = OTHER_CONVENTIONAL_PATTERN.exec(subject);
        if (otherMatch) {
          formatted = formatScopeSummary(otherMatch[1], otherMatch[2] ?? "");
        }
      }
    }

    const prMatch = PR_SUFFIX_PATTERN.exec(subject);
    if (prMatch?.[1]) {
      if (seenPrs.has(prMatch[1])) continue;
      seenPrs.add(prMatch[1]);
    }
    const dedupeKey = formatted.toLowerCase();
    if (seenKeys.has(dedupeKey)) continue;
    seenKeys.add(dedupeKey);

    if (bucket === "features") features.push(formatted);
    else if (bucket === "fixes") fixes.push(formatted);
    else other.push(formatted);
  }

  const totalFiltered = features.length + fixes.length + other.length;
  const slots = allocateSectionSlots(
    { features: features.length, fixes: fixes.length, other: other.length },
    Math.max(0, maxItems),
  );
  const shownFeatures = features.slice(0, slots.features);
  const shownFixes = fixes.slice(0, slots.fixes);
  const shownOther = other.slice(0, slots.other);

  return {
    features: shownFeatures,
    fixes: shownFixes,
    other: shownOther,
    totalShown: shownFeatures.length + shownFixes.length + shownOther.length,
    totalFiltered,
  };
}

export function renderPublicReleaseBody(input: {
  readonly sourceRepo: string;
  readonly targetRepo: string;
  readonly tag: string;
  readonly downloads: readonly DesktopDownloadRow[];
  readonly changelog: ClassifiedChangelog;
  readonly previousTag: string | null;
}): string {
  const sections: string[] = [];
  sections.push(renderDownloadsSection(input.downloads, input.sourceRepo, input.tag));

  const changeLines: string[] = ["## What's Changed"];
  if (input.changelog.totalShown === 0) {
    changeLines.push("", "Maintenance and reliability updates.");
  } else {
    if (input.changelog.features.length > 0) {
      changeLines.push("", "### Features", "");
      for (const item of input.changelog.features) changeLines.push(`- ${item}`);
    }
    if (input.changelog.fixes.length > 0) {
      changeLines.push("", "### Fixes", "");
      for (const item of input.changelog.fixes) changeLines.push(`- ${item}`);
    }
    if (input.changelog.other.length > 0) {
      changeLines.push("", "### Other", "");
      for (const item of input.changelog.other) changeLines.push(`- ${item}`);
    }
    const omitted = input.changelog.totalFiltered - input.changelog.totalShown;
    if (omitted > 0) {
      changeLines.push("", `_...and ${omitted} more change${omitted === 1 ? "" : "s"}._`);
    }
  }

  if (input.previousTag !== null) {
    const compareUrl = `https://github.com/${input.targetRepo}/compare/${encodeURIComponent(input.previousTag)}...${encodeURIComponent(input.tag)}`;
    changeLines.push("", `**Full Changelog**: [\`${input.previousTag}...${input.tag}\`](${compareUrl})`);
  }
  sections.push(changeLines.join("\n"));

  const sourceReleaseUrl = `https://github.com/${input.sourceRepo}/releases/tag/${encodeURIComponent(input.tag)}`;
  sections.push(
    [
      "## Verification & All Assets",
      "",
      `Host binaries, install scripts, checksums (\`SHA256SUMS\`), and signatures are available in [\`${input.sourceRepo}\` (\`${input.tag}\`)](${sourceReleaseUrl}).`,
    ].join("\n"),
  );

  return `${sections.join("\n\n")}\n`;
}
