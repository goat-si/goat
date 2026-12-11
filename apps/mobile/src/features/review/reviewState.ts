import { useAtomValue } from "@effect/atom-react";

import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import { Atom } from "effect/reactivity";

import { scopedThreadKey } from "../../lib/scopedEntities";
import { registerMemoryWarningEviction } from "../../lib/memoryWarningHooks";
import { appAtomRegistry } from "../../state/atom-registry";
import { clearReviewCommentTarget } from "./reviewCommentSelection";
import { buildReviewParsedDiff, type ReviewParsedDiff } from "./reviewModel";

const EMPTY_REVIEW_SECTION_FILE_IDS = Object.freeze<
  Readonly<Record<string, ReadonlyArray<string> | undefined>>
>({});

/** Review UI state (section, expanded, revealed and viewed files) is kept for this many threads, least recent first out. */
export const MAX_REVIEW_THREAD_UI_STATES = 32;

interface ReviewThreadUiState {
  readonly selectedSectionId: string | null;
  readonly expandedFileIdsBySection: Readonly<Record<string, ReadonlyArray<string> | undefined>>;
  readonly revealedLargeFileIdsBySection: Readonly<
    Record<string, ReadonlyArray<string> | undefined>
  >;
  readonly viewedFileIdsBySection: Readonly<Record<string, ReadonlyArray<string> | undefined>>;
}

const EMPTY_REVIEW_THREAD_UI_STATE: ReviewThreadUiState = Object.freeze({
  selectedSectionId: null,
  expandedFileIdsBySection: EMPTY_REVIEW_SECTION_FILE_IDS,
  revealedLargeFileIdsBySection: EMPTY_REVIEW_SECTION_FILE_IDS,
  viewedFileIdsBySection: EMPTY_REVIEW_SECTION_FILE_IDS,
});

// One store instead of a kept-alive atom per thread and field: Atom.family never forgets a key on Hermes
// (no FinalizationRegistry), so per-thread families grew for the whole session. Map order is recency order.
const reviewThreadUiStatesAtom = Atom.make<ReadonlyMap<string, ReviewThreadUiState>>(
  new Map(),
).pipe(Atom.keepAlive, Atom.withLabel("mobile:review:thread-ui-states"));

function updateReviewThreadUiState(
  threadKey: string,
  update: (current: ReviewThreadUiState) => ReviewThreadUiState,
): void {
  const states = appAtomRegistry.get(reviewThreadUiStatesAtom);
  const current = states.get(threadKey) ?? EMPTY_REVIEW_THREAD_UI_STATE;
  const nextState = update(current);
  if (nextState === current && states.has(threadKey)) return;
  const next = new Map(states);
  next.delete(threadKey);
  next.set(threadKey, nextState);
  for (const oldestKey of next.keys()) {
    if (next.size <= MAX_REVIEW_THREAD_UI_STATES) break;
    next.delete(oldestKey);
  }
  appAtomRegistry.set(reviewThreadUiStatesAtom, next);
}

/** Number of threads with review UI state held in memory. */
export function reviewThreadUiStateCount(): number {
  return appAtomRegistry.get(reviewThreadUiStatesAtom).size;
}

/** Drops review UI state of every thread except the most recent `keep` (memory warning). */
export function trimReviewThreadUiStates(keep = 1): number {
  const states = appAtomRegistry.get(reviewThreadUiStatesAtom);
  const drop = states.size - Math.max(0, keep);
  if (drop <= 0) return 0;
  appAtomRegistry.set(reviewThreadUiStatesAtom, new Map([...states].slice(drop)));
  return drop;
}

registerMemoryWarningEviction(() => {
  trimReviewThreadUiStates(1);
});

export const MAX_CACHED_REVIEW_DIFFS = 8;
// This bounds source string length, not the parsed or native heap size.
export const MAX_CACHED_REVIEW_SOURCE_CHARACTERS = 4 * 1024 * 1024;

interface CachedReviewParsedDiff {
  readonly diff: string | null;
  readonly parsed: ReviewParsedDiff;
  readonly sourceCharacterCount: number;
}

const reviewParsedDiffCacheAtom = Atom.make(() => ({
  entries: new Map<string, CachedReviewParsedDiff>(),
  sourceCharacterCount: 0,
})).pipe(Atom.keepAlive, Atom.withLabel("mobile:review:parsed-diffs"));

export interface ReviewCacheForThread {
  readonly threadKey: string | null;
  readonly selectedSectionId: string | null;
  readonly expandedFileIdsBySection: Readonly<Record<string, ReadonlyArray<string> | undefined>>;
  readonly revealedLargeFileIdsBySection: Readonly<
    Record<string, ReadonlyArray<string> | undefined>
  >;
  readonly viewedFileIdsBySection: Readonly<Record<string, ReadonlyArray<string> | undefined>>;
}

function buildThreadKey(input: {
  readonly environmentId?: EnvironmentId;
  readonly threadId?: ThreadId;
}): string | null {
  return input.environmentId && input.threadId
    ? scopedThreadKey(input.environmentId, input.threadId)
    : null;
}

function buildSectionCacheKey(threadKey: string, sectionId: string): string {
  return `${threadKey}:${sectionId}`;
}

export function useReviewCacheForThread(input: {
  readonly environmentId?: EnvironmentId;
  readonly threadId?: ThreadId;
}): ReviewCacheForThread {
  const threadKey = buildThreadKey(input);
  const state = useAtomValue(reviewThreadUiStatesAtom, (states) =>
    threadKey === null
      ? EMPTY_REVIEW_THREAD_UI_STATE
      : (states.get(threadKey) ?? EMPTY_REVIEW_THREAD_UI_STATE),
  );
  const {
    selectedSectionId,
    expandedFileIdsBySection,
    revealedLargeFileIdsBySection,
    viewedFileIdsBySection,
  } = state;

  return {
    threadKey,
    selectedSectionId,
    expandedFileIdsBySection,
    revealedLargeFileIdsBySection,
    viewedFileIdsBySection,
  };
}

export function setReviewSelectedSectionId(threadKey: string, sectionId: string | null): void {
  // A line selection belongs to the section it was made in; switching away drops it, so
  // switching back does not bring back a range over lines that may have changed.
  clearReviewCommentTarget();
  updateReviewThreadUiState(threadKey, (current) =>
    current.selectedSectionId === sectionId ? current : { ...current, selectedSectionId: sectionId },
  );
}

export function updateReviewExpandedFileIds(
  threadKey: string,
  sectionId: string,
  update: (current: ReadonlyArray<string> | undefined) => ReadonlyArray<string> | undefined,
): void {
  updateReviewThreadUiState(threadKey, (current) => ({
    ...current,
    expandedFileIdsBySection: {
      ...current.expandedFileIdsBySection,
      [sectionId]: update(current.expandedFileIdsBySection[sectionId]),
    },
  }));
}

export function updateReviewViewedFileIds(
  threadKey: string,
  sectionId: string,
  update: (current: ReadonlyArray<string> | undefined) => ReadonlyArray<string> | undefined,
): void {
  updateReviewThreadUiState(threadKey, (current) => ({
    ...current,
    viewedFileIdsBySection: {
      ...current.viewedFileIdsBySection,
      [sectionId]: update(current.viewedFileIdsBySection[sectionId]),
    },
  }));
}

export function getReviewParsedDiffSourceCharacterCount(input: {
  readonly threadKey: string;
  readonly sectionId: string;
  readonly diff: string | null;
}): number {
  const sourceCharacterCount = input.diff?.length ?? 0;
  const cache = appAtomRegistry.get(reviewParsedDiffCacheAtom);
  const cached = cache.entries.get(buildSectionCacheKey(input.threadKey, input.sectionId));
  return cached && cached.diff === (input.diff?.trim() ?? null)
    ? Math.max(sourceCharacterCount, cached.sourceCharacterCount)
    : sourceCharacterCount;
}

export function getCachedReviewParsedDiff(input: {
  readonly threadKey: string | null;
  readonly sectionId: string | null;
  readonly diff: string | null | undefined;
}): ReviewParsedDiff {
  if (!input.threadKey || !input.sectionId) {
    return buildReviewParsedDiff(input.diff, input.sectionId ?? "mobile-review");
  }

  const cacheKey = buildSectionCacheKey(input.threadKey, input.sectionId);
  const normalizedDiff = input.diff?.trim() ?? null;
  const cache = appAtomRegistry.get(reviewParsedDiffCacheAtom);
  const cached = cache.entries.get(cacheKey);
  if (cached && cached.diff === normalizedDiff) {
    cache.entries.delete(cacheKey);
    cache.entries.set(cacheKey, cached);
    return cached.parsed;
  }

  const parsed = buildReviewParsedDiff(input.diff, input.sectionId);
  if (cached) {
    cache.entries.delete(cacheKey);
    cache.sourceCharacterCount -= cached.sourceCharacterCount;
  }
  const sourceCharacterCount = input.diff?.length ?? 0;
  if (sourceCharacterCount > MAX_CACHED_REVIEW_SOURCE_CHARACTERS) {
    return parsed;
  }

  for (const [oldestKey, oldest] of cache.entries) {
    if (
      cache.entries.size < MAX_CACHED_REVIEW_DIFFS &&
      cache.sourceCharacterCount + sourceCharacterCount <= MAX_CACHED_REVIEW_SOURCE_CHARACTERS
    ) {
      break;
    }
    cache.entries.delete(oldestKey);
    cache.sourceCharacterCount -= oldest.sourceCharacterCount;
  }
  cache.entries.set(cacheKey, {
    diff: normalizedDiff,
    parsed,
    sourceCharacterCount,
  });
  cache.sourceCharacterCount += sourceCharacterCount;
  return parsed;
}
