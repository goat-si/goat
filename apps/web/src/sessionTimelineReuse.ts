import {
  type OrchestrationV2ProjectedTurnItem,
  type OrchestrationV2TurnItem,
} from "@goat/contracts";
import { turnItemCreatedAt } from "@goat/client-runtime/work-log/turn-item-entry";
import { mcpAppFromToolItem } from "@goat/shared/toolOutput";
import * as DateTime from "effect/DateTime";
import * as Equal from "effect/Equal";
import { shallow } from "zustand/vanilla/shallow";
import type {
  TimelineEntriesInput,
  TimelineEntriesProjection,
  TimelineEntry,
} from "./session-logic";
import type { ChatMessage } from "./types";

const projectedItemCreatedAt = turnItemCreatedAt;

export function isStreamingMessageTextUpdate(previous: ChatMessage, next: ChatMessage): boolean {
  if (
    previous.role !== "assistant" ||
    next.role !== "assistant" ||
    !previous.streaming ||
    !next.streaming
  ) {
    return false;
  }
  const { text: _previousText, updatedAt: _previousUpdatedAt, ...previousMetadata } = previous;
  const { text: _nextText, updatedAt: _nextUpdatedAt, ...nextMetadata } = next;
  return shallow(previousMetadata, nextMetadata);
}

function streamedTextMetadata(item: OrchestrationV2TurnItem) {
  if (item.type === "proposed_plan" && item.streaming) {
    const { markdown: _markdown, updatedAt: _updatedAt, ...metadata } = item;
    return metadata;
  }
  if ((item.type === "assistant_message" || item.type === "reasoning") && item.streaming) {
    const { text: _text, updatedAt: _updatedAt, ...metadata } = item;
    return metadata;
  }
  return null;
}

/**
 * Compares two projected turn items ignoring `position`, which `renumberVisible`
 * shifts on every older-history prepend without changing the item's payload.
 */
export function sameProjectedItemPayload(
  a: OrchestrationV2ProjectedTurnItem | undefined,
  b: OrchestrationV2ProjectedTurnItem | undefined,
): boolean {
  return (
    a === b ||
    (a !== undefined &&
      b !== undefined &&
      a.sourceThreadId === b.sourceThreadId &&
      a.sourceItemId === b.sourceItemId &&
      a.visibility === b.visibility &&
      a.item === b.item)
  );
}

export function isStreamingTurnItemTextUpdate(
  previous: OrchestrationV2ProjectedTurnItem,
  next: OrchestrationV2ProjectedTurnItem,
): boolean {
  const { item: previousItem, position: _previousPosition, ...previousSource } = previous;
  const { item: nextItem, position: _nextPosition, ...nextSource } = next;
  const previousMetadata = streamedTextMetadata(previousItem);
  const nextMetadata = streamedTextMetadata(nextItem);
  if (
    previousMetadata === null ||
    nextMetadata === null ||
    !shallow(previousSource, nextSource) ||
    projectedItemCreatedAt(previous) !== projectedItemCreatedAt(next)
  ) {
    return false;
  }
  // Wire decoding recreates timestamps and attachments; compare only the changed item's metadata.
  return Equal.equals(previousMetadata, nextMetadata);
}

/**
 * A changed tool or work item maps to exactly one entry with the item's id.
 * Messages and question answers take part in cross-entry dedupe, and anchored
 * messages are placed by createdAt, so those changes rebuild.
 */
function canRederiveInPlace(
  input: TimelineEntriesInput,
  previousItem: OrchestrationV2ProjectedTurnItem,
  item: OrchestrationV2ProjectedTurnItem,
): boolean {
  return (
    item.item.id === previousItem.item.id &&
    item.item.type === previousItem.item.type &&
    item.item.type !== "user_message" &&
    item.item.type !== "assistant_message" &&
    item.item.type !== "user_input_request" &&
    // An app call projects two entries; in-place reuse replaces one.
    (previousItem.item.type !== "dynamic_tool" ||
      mcpAppFromToolItem(previousItem.item) === undefined) &&
    ((input.anchoredMessages?.length ?? 0) === 0 ||
      projectedItemCreatedAt(item) === projectedItemCreatedAt(previousItem))
  );
}

/** Entries read only each plan's status; streaming plans rebuild artifacts with every delta. */
function samePlanStatuses(
  next: TimelineEntriesInput["plans"],
  previous: TimelineEntriesInput["plans"],
): boolean {
  if (next === previous) return true;
  if (next === undefined || previous === undefined || next.length !== previous.length) return false;
  return next.every((plan, index) => {
    const before = previous[index];
    return (
      before !== undefined &&
      plan.id === before.id &&
      plan.kind === before.kind &&
      plan.status === before.status
    );
  });
}

function hasCrossEntryAnswerItem(rows: ReadonlyArray<OrchestrationV2ProjectedTurnItem>): boolean {
  return rows.some(
    ({ item }) =>
      (item.type === "user_input_request" && item.questionAnswer !== undefined) ||
      (item.type === "user_message" && item.messageId.startsWith("async-answer:")),
  );
}

function rebindRenumberedEntry(
  entry: TimelineEntry,
  renumberedByItem: ReadonlyMap<OrchestrationV2TurnItem, OrchestrationV2ProjectedTurnItem>,
): TimelineEntry {
  if (entry.kind === "message" && entry.projectedItem !== undefined) {
    const next = renumberedByItem.get(entry.projectedItem.item);
    return next === undefined ? entry : { ...entry, projectedItem: next };
  }
  if (entry.kind === "event") {
    const next = renumberedByItem.get(entry.projectedItem.item);
    return next === undefined ? entry : { ...entry, projectedItem: next };
  }
  if (entry.kind === "work" && entry.entry.projectedItem !== undefined) {
    const next = renumberedByItem.get(entry.entry.projectedItem.item);
    return next === undefined
      ? entry
      : { ...entry, entry: { ...entry.entry, projectedItem: next } };
  }
  return entry;
}

export function reuseTimelineEntries(
  input: TimelineEntriesInput,
  previous: TimelineEntriesProjection,
  deriveEntries: (input: TimelineEntriesInput) => TimelineEntry[],
): TimelineEntry[] | null {
  const before = previous.input;
  if (
    input.visibleTurnItems.length < before.visibleTurnItems.length ||
    !shallow(input.optimisticMessages, before.optimisticMessages) ||
    !shallow(input.anchoredMessages, before.anchoredMessages) ||
    !shallow(input.attachmentUrlById, before.attachmentUrlById) ||
    !shallow(input.attempts, before.attempts) ||
    !shallow(input.nodes, before.nodes) ||
    !samePlanStatuses(input.plans, before.plans)
  ) {
    return null;
  }
  const delta = input.visibleTurnItems.length - before.visibleTurnItems.length;
  const appended = delta > 0;
  // Keep full projection until committed items interleave and deduplicate anchored/optimistic messages.
  if (
    appended &&
    (input.optimisticMessages.length > 0 || (input.anchoredMessages?.length ?? 0) > 0)
  ) {
    return null;
  }
  // Prefix-prepend fast path for "Load earlier": reuse existing suffix entries without re-deriving
  // payloads when the prepended page does not cross a run boundary or fold cross-entry answers.
  const firstBefore = before.visibleTurnItems[0];
  if (appended && firstBefore !== undefined) {
    const prepended = input.visibleTurnItems.slice(0, delta);
    const cleanSeam =
      firstBefore.item.runId === null
        ? firstBefore.item.type === "user_message"
        : !prepended.some((row) => row.item.runId === firstBefore.item.runId);
    if (
      cleanSeam &&
      before.visibleTurnItems.every((previousItem, index) =>
        sameProjectedItemPayload(input.visibleTurnItems[delta + index], previousItem),
      )
    ) {
      if (hasCrossEntryAnswerItem(prepended)) return null;
      const renumberedByItem = new Map<OrchestrationV2TurnItem, OrchestrationV2ProjectedTurnItem>();
      for (let index = 0; index < before.visibleTurnItems.length; index += 1) {
        const previousItem = before.visibleTurnItems[index];
        const nextItem = input.visibleTurnItems[delta + index];
        if (previousItem !== undefined && nextItem !== undefined && nextItem !== previousItem) {
          renumberedByItem.set(previousItem.item, nextItem);
        }
      }
      const reusedSuffix =
        renumberedByItem.size === 0
          ? previous.entries
          : previous.entries.map((entry) => rebindRenumberedEntry(entry, renumberedByItem));
      return [...deriveEntries({ ...input, visibleTurnItems: prepended }), ...reusedSuffix];
    }
  }
  // Answer rows can replace a message already present in the retained prefix.
  if (
    appended &&
    hasCrossEntryAnswerItem(input.visibleTurnItems.slice(before.visibleTurnItems.length))
  ) {
    return null;
  }
  const replacements = new Map<OrchestrationV2TurnItem, OrchestrationV2ProjectedTurnItem>();
  const renumberedByItem = new Map<OrchestrationV2TurnItem, OrchestrationV2ProjectedTurnItem>();
  const changedItems: OrchestrationV2ProjectedTurnItem[] = [];
  for (let index = 0; index < before.visibleTurnItems.length; index += 1) {
    const previousItem = before.visibleTurnItems[index];
    const item = input.visibleTurnItems[index];
    if (previousItem === undefined || item === undefined) return null;
    if (item === previousItem) continue;
    if (sameProjectedItemPayload(previousItem, item)) {
      renumberedByItem.set(previousItem.item, item);
      continue;
    }
    // Reasoning and plan text re-derive below; only assistant text patches the message.
    if (
      item.item.type === "assistant_message" &&
      isStreamingTurnItemTextUpdate(previousItem, item)
    ) {
      replacements.set(previousItem.item, item);
      continue;
    }
    if (!canRederiveInPlace(input, previousItem, item)) return null;
    changedItems.push(item);
  }
  // One batch keeps the attempt/node/plan lookups to a single build.
  const rederived =
    changedItems.length === 0
      ? []
      : deriveEntries({
          ...input,
          visibleTurnItems: changedItems,
          optimisticMessages: [],
          anchoredMessages: [],
        });
  if (
    rederived.length !== changedItems.length ||
    rederived.some((entry, index) => {
      const changed = changedItems[index];
      return changed === undefined || entry.id !== changed.item.id;
    })
  ) {
    return null;
  }
  const rederivedEntries = new Map(rederived.map((entry) => [entry.id, entry]));
  if (
    replacements.size === 0 &&
    rederivedEntries.size === 0 &&
    renumberedByItem.size === 0 &&
    !appended
  ) {
    return previous.entries;
  }
  let rederivedCount = 0;
  const entries = previous.entries.map((entry): TimelineEntry => {
    const rederivedEntry = rederivedEntries.get(entry.id);
    if (rederivedEntry !== undefined) {
      rederivedCount += 1;
      return rederivedEntry;
    }
    const row =
      entry.kind === "message" && entry.projectedItem !== undefined
        ? replacements.get(entry.projectedItem.item)
        : undefined;
    if (entry.kind === "message" && row?.item.type === "assistant_message") {
      return {
        ...entry,
        projectedItem: row,
        message: {
          ...entry.message,
          text: row.item.text,
          updatedAt: DateTime.formatIso(row.item.updatedAt),
        },
      };
    }
    return renumberedByItem.size === 0 ? entry : rebindRenumberedEntry(entry, renumberedByItem);
  });
  if (rederivedCount !== rederivedEntries.size) return null;
  if (appended) {
    entries.push(
      ...deriveEntries({
        ...input,
        visibleTurnItems: input.visibleTurnItems.slice(before.visibleTurnItems.length),
      }),
    );
  }
  return entries;
}
