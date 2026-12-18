import { formatProviderSkillDisplayName } from "@goat2/client/inline-skills";
import type { ComposerContextRecord, EnvironmentId, ThreadId } from "@goat2/contracts";
import {
  composerChipSizeSuffix,
  contextChipIcon,
  contextChipPresentation,
  contextRecordFileName,
  type ContextChipIconRef,
  UNAVAILABLE_CONTEXT_CHIP_PRESENTATION,
} from "./composerChipPresentation";
import type { SelectableMarkdownSkill } from "../native/SelectableMarkdownText.types";
import {
  formatComposerContextHref,
  parseComposerContextHref,
} from "@goat2/shared/composerContextReferences";
import { THREAD_LINK_PROTOCOLS } from "@goat2/contracts/legacyT3Names";
import { hasThreadLinks, parseThreadLinkHref } from "@goat2/shared/threadLinks";

const THREAD_LINK_HREF_IN_MARKDOWN = new RegExp(
  String.raw`\]\(<?((?:${THREAD_LINK_PROTOCOLS.join("|")}):\/\/v1\/[^\s>)]+)>?\)`,
  "g",
);

export function enrichedContextLinkPresentation(
  href: string,
  records?: ReadonlyArray<ComposerContextRecord>,
): { accent?: string; icon: ContextChipIconRef; label?: string; neutralPill?: boolean } | undefined {
  const reference = parseComposerContextHref(href);
  if (!reference) return undefined;
  const record = records?.find((candidate) => candidate.contextId === reference.contextId);
  const presentation =
    records && !record
      ? UNAVAILABLE_CONTEXT_CHIP_PRESENTATION
      : contextChipPresentation(reference.kind, record);
  const size = composerChipSizeSuffix(record);
  return {
    ...(presentation.accent ? { accent: presentation.accent } : {}),
    ...(presentation.neutralPill ? { neutralPill: true } : {}),
    icon: contextChipIcon(presentation, contextRecordFileName(record)),
    ...(record && size ? { label: `${record.label} · ${size}` } : {}),
  };
}

export function enrichedThreadLinkPresentation(
  href: string,
): { accent?: string; icon: ContextChipIconRef; neutralPill?: boolean } | undefined {
  if (!parseThreadLinkHref(href)) return undefined;
  const presentation = contextChipPresentation("thread");
  return {
    ...(presentation.accent ? { accent: presentation.accent } : {}),
    ...(presentation.neutralPill ? { neutralPill: true } : {}),
    icon: contextChipIcon(presentation, ""),
  };
}

export interface ThreadChipTarget {
  readonly href: string;
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly link: boolean;
}

export function threadChipTargets(
  environmentId: EnvironmentId,
  markdown: string,
  records?: ReadonlyArray<ComposerContextRecord>,
): ReadonlyArray<ThreadChipTarget> {
  const targets = new Map<string, ThreadChipTarget>();
  if (hasThreadLinks(markdown)) {
    for (const [, href = ""] of markdown.matchAll(THREAD_LINK_HREF_IN_MARKDOWN)) {
      const threadId = parseThreadLinkHref(href);
      if (threadId) targets.set(href, { href, environmentId, threadId, link: true });
    }
  }
  for (const record of records ?? []) {
    if (record.kind !== "thread" || !("threadId" in record)) continue;
    const href = formatComposerContextHref("thread", record.contextId);
    targets.set(href, {
      href,
      environmentId: record.environmentId,
      threadId: record.threadId,
      link: false,
    });
  }
  return [...targets.values()];
}

export function enrichedLinkVariantPattern(url: string) {
  return `^${url.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}$`;
}

/** Web's cap for a thread chip in prose: min(24rem, 100%) (`ContextChip.tsx`, the neutral pill). */
const LINK_PILL_MAX_WIDTH = 384;
/**
 * The share of the text column a pill may take. Native pills otherwise grow to the full text width,
 * and line breaking keeps the punctuation around a link on its line (`(` before, `):` after),
 * so a long thread title left `(` and `):` on lines of their own. The rest of the column
 * covers nested list indents and that punctuation.
 */
const LINK_PILL_WINDOW_SHARE = 0.6;

/**
 * The widest a thread pill draws in a text column this wide (the window where the column is
 * unknown); its label ends in an ellipsis past it. 0 lets native use the text width.
 */
export function enrichedLinkPillMaxWidth(columnWidth: number): number {
  if (!Number.isFinite(columnWidth) || columnWidth <= 0) return 0;
  return Math.floor(Math.min(LINK_PILL_MAX_WIDTH, columnWidth * LINK_PILL_WINDOW_SHARE));
}

export const ENRICHED_INLINE_FILE_LINK_REGEX =
  /^(?!\S*:\/\/)(?:(?:\.{1,2}[\\/]|~[\\/]|\/(?:Users|home|tmp|var|etc|opt|mnt|Volumes|private|root|usr|bin|sbin|lib|lib64|srv|dev|proc|sys|run|boot|media|workspace|workspaces)\/|[A-Za-z]:[\\/])[^\s`]+|(?:[\p{L}\p{M}\p{N}._-]+[\\/])+[\p{L}\p{M}\p{N}._-]+\.[A-Za-z0-9_-]+(?::\d+(?::\d+|-\d+)?)?|[\p{L}\p{M}\p{N}._-]+\.[A-Za-z0-9_-]+:\d+(?::\d+|-\d+)?)$/u;

export function enrichedSkillLinkRegex(skills?: ReadonlyArray<SelectableMarkdownSkill>) {
  const names = [...new Set(skills?.map((skill) => skill.name) ?? [])].filter(Boolean);
  if (names.length === 0) return null;
  names.sort((a, b) => b.length - a.length);
  const alternatives = names.map((name) => name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  return new RegExp(
    `(?<![A-Za-z0-9_-])(?<!\\p{Sc})\\p{Sc}(?:${alternatives.join("|")})(?![A-Za-z0-9_-])`,
    "u",
  );
}

export const enrichedSkillDisplayName = formatProviderSkillDisplayName;

export function enrichedSkillReference(
  url: string,
  skills?: ReadonlyArray<SelectableMarkdownSkill>,
) {
  const match = /^\p{Sc}(.+)$/u.exec(url);
  return match ? skills?.find((skill) => skill.name === match[1]) : undefined;
}

export function enrichedSkillInstructionsPath(skill: SelectableMarkdownSkill) {
  return skill.path && !/^[a-z][a-z\d+.-]*:\/\//i.test(skill.path) ? skill.path : undefined;
}
