// Shared golden vectors with crates/goat2-client-core: every section of
// crates/goat2-client-core/tests/fixtures/client-rules.json runs here through the TypeScript rules and in Rust through
// crates/goat2-client-core/tests/client_rules_golden.rs. The pairs are listed in scripts/client-parity-pairs.json.
import type { InputModeKnown, LogLine, MachineRef, ReplayGap } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import { HISTORY_CONTEXT_MESSAGES, HISTORY_HITS_PER_THREAD, HISTORY_PAGE_SIZE } from "./appState/historySearch.ts";
import { approvalRequestKind } from "./approvalKind.ts";
import { ARTIFACT_MAX_PINNED_VERSIONS, artifactPinToggle } from "./artifactPins.ts";
import {
  RECONNECT_BASE_DELAY_MS,
  RECONNECT_HEALTHY_RESET_MS,
  RECONNECT_MAX_DELAY_MS,
  createReconnectBackoff,
  type BackoffPolicy,
} from "./backoff.ts";
import { makeLauncherOwnerIndex } from "./cardSync.ts";
import { delegatedTaskSummary, mapChildNotificationOutcome, parseChildCompletionWakeHeader } from "./childSubagents.ts";
import { followUpModeOf, type FollowUpBehaviorSetting } from "./followUpMode.ts";
import { foldMachineInterest, type ElevatedMachineInterest } from "./machineInterest.ts";
import { parsePrWatchWake } from "./prWatchWake.ts";
import { applyQueueFoldLine, emptyFold } from "./queueFold.ts";
import {
  REMOTE_BOT_COMMAND_TYPES,
  REMOTE_PANEL_COMMAND_TYPES,
  REMOTE_PROVIDER_FLOW_COMMAND_TYPES,
  REMOTE_PROVIDER_SETUP_COMMAND_TYPES,
  REMOTE_SETTINGS_COMMAND_TYPES,
  REMOTE_SKILLS_MCP_COMMAND_TYPES,
  remotePanelsOutdatedError,
} from "./remoteCommandGates.ts";
import { remoteSettingsOutdatedError } from "./remoteSettingsFeeds.ts";
import { remoteStorageOutdatedError } from "./remoteStorageCleanup.ts";
import { COMPACTION_SUGGESTION_MIN_TOKENS } from "./shared/claudeCompaction.ts";
import { codexArtifactTemplatePresentationLabel, resolveCodexArtifactTemplate } from "./shared/codexArtifactTemplates.ts";
import { detectComposerTrigger, serializeComposerFileLink } from "./shared/composerTrigger.ts";
import { maskMarkdownFrontmatter } from "./shared/markdownFrontmatter.ts";
import { parseMarkdownFileLink } from "./shared/markdownLinks.ts";
import { parsePullRequestQuery } from "./shared/pullRequestQuery.ts";
import { parseRemoteReports } from "./shared/remoteReports.ts";
import { runStatusPresentation } from "./shared/scheduledTaskRun.ts";
import { findThreadSearchOccurrences } from "./shared/threadSearch.ts";
import { decodeTerminalBinaryFrame } from "./terminalBinaryFrame.ts";
import { replaySharedGolden, type Json } from "./testing/sharedGolden.test-utils.ts";
import { decodeRemoteMachineThreadId, encodeRemoteMachineThreadId } from "./threadIdentity.ts";
import { FINISHED_OUTPUTS_KEPT, advanceReplayGap, mergeReplayGap } from "./threadSync.ts";
import { parseScopedUsageLedgerCommandValue } from "./usageLedger.ts";
import { usageLimitRecovery } from "./usageLimitRecovery.ts";

const CONSTANTS: Readonly<Record<string, number>> = {
  compactionSuggestionMinTokens: COMPACTION_SUGGESTION_MIN_TOKENS,
  historyPageSize: HISTORY_PAGE_SIZE,
  historyHitsPerThread: HISTORY_HITS_PER_THREAD,
  historyContextMessages: HISTORY_CONTEXT_MESSAGES,
  finishedOutputsKept: FINISHED_OUTPUTS_KEPT,
  artifactMaxPinnedVersions: ARTIFACT_MAX_PINNED_VERSIONS,
  reconnectBaseDelayMs: RECONNECT_BASE_DELAY_MS,
  reconnectMaxDelayMs: RECONNECT_MAX_DELAY_MS,
  reconnectHealthyResetMs: RECONNECT_HEALTHY_RESET_MS,
};

const COMMAND_TABLES: Readonly<Record<string, ReadonlySet<string>>> = {
  panel: REMOTE_PANEL_COMMAND_TYPES,
  settings: REMOTE_SETTINGS_COMMAND_TYPES,
  providerSetup: REMOTE_PROVIDER_SETUP_COMMAND_TYPES,
  providerFlow: REMOTE_PROVIDER_FLOW_COMMAND_TYPES,
  bot: REMOTE_BOT_COMMAND_TYPES,
  skillsMcp: REMOTE_SKILLS_MCP_COMMAND_TYPES,
};

const OUTDATED_ERRORS: Readonly<Record<string, (machine: MachineRef) => object>> = {
  panels: remotePanelsOutdatedError,
  settings: remoteSettingsOutdatedError,
  storage: remoteStorageOutdatedError,
};

type BackoffStep =
  | { readonly op: "next"; readonly sample: number }
  | { readonly op: "connected" | "disconnected"; readonly atMs: number }
  | { readonly op: "networkChange" };

interface LauncherInput {
  readonly hostNodeId: string | null;
  readonly environmentId: string | null;
  readonly cards: readonly { readonly id: string; readonly nodeId: string | null }[];
  readonly launcher: { readonly threadId: string; readonly environmentId: string | null };
  readonly childNodeId: string | null;
}

const held = (id: string, nodeId: string | null) => ({ id, ...(nodeId === null ? {} : { machine: { nodeId } }) });

function launcherOwner(input: LauncherInput): Json {
  const child = held("thr_child", input.childNodeId);
  const owners = makeLauncherOwnerIndex([...input.cards.map((card) => held(card.id, card.nodeId)), child], {
    hostNodeId: input.hostNodeId ?? undefined,
    environmentId: input.environmentId ?? undefined,
  });
  const owner = owners.ownerOf(input.launcher, child);
  return owner === undefined ? { owner: "unknown" } : owner === null ? { owner: "host" } : { owner: "node", nodeId: owner };
}

function backoffDelays(input: { readonly policy: BackoffPolicy; readonly healthyResetMs: number; readonly steps: readonly BackoffStep[] }): Json {
  let sample = 0;
  const backoff = createReconnectBackoff({ policy: input.policy, healthyResetMs: input.healthyResetMs, random: () => sample });
  const delays: number[] = [];
  for (const step of input.steps) {
    if (step.op === "next") {
      sample = step.sample;
      delays.push(backoff.nextDelayMs());
    } else if (step.op === "connected") backoff.onConnected(step.atMs);
    else if (step.op === "disconnected") backoff.onDisconnected(step.atMs);
    else backoff.resetOnNetworkChange();
  }
  return { delays, attempt: backoff.getAttempt() };
}

function terminalFrame(hex: string): Json {
  const bytes = Uint8Array.from(hex.match(/../g) ?? [], (pair) => Number.parseInt(pair, 16));
  const decoded = decodeTerminalBinaryFrame(bytes);
  if (!decoded.ok) return { error: decoded.reason };
  const { subId, terminalId, cursor, bytes: data, gap, reset, seq } = decoded.frame;
  return { subId, terminalId, epoch: cursor.epoch, position: cursor.position, gap: gap === true, reset: reset === true, ...(seq === undefined ? {} : { seq }), data: [...data] };
}

function childWake(text: string): Json {
  const header = parseChildCompletionWakeHeader(text);
  if (header === null) return null;
  const outcome = mapChildNotificationOutcome(header.status);
  return { ...header, outcome, summary: delegatedTaskSummary(header.title, outcome) };
}

function prWatchWake(text: string): Json {
  const wake = parsePrWatchWake(text);
  if (wake === null) return null;
  return wake.items.map((item) => ({
    number: item.number,
    url: item.url,
    status: item.status,
    stoppedWatching: item.stoppedWatching,
    events: item.events.map((event) => ({
      kind: event.kind,
      count: event.count ?? null,
      required: event.required === true,
      commit: event.commit ?? null,
      base: event.base ?? null,
      text: event.text ?? null,
      earlier: event.earlier,
      details: event.details.map((detail) => ({ text: detail.text, url: detail.url ?? null })),
    })),
  }));
}

function pullRequestQuery(query: string): Json {
  const { text, filters } = parsePullRequestQuery(query);
  return {
    text,
    draft: filters.draft ?? null,
    review: filters.review ?? null,
    checks: filters.checks ?? null,
    labels: filters.labels ?? [],
    excludedLabels: filters.excludedLabels ?? [],
    author: filters.author ?? null,
  };
}

function codexTemplate(attributes: Readonly<Record<string, string>>): Json {
  const template = resolveCodexArtifactTemplate(attributes);
  if (template === null) return null;
  return { ...template, galleryKind: template.galleryKind ?? null, label: codexArtifactTemplatePresentationLabel(template.artifactKind) };
}

function usageLedgerScope(value: unknown): Json {
  const scoped = parseScopedUsageLedgerCommandValue(value);
  return scoped === null ? null : { machines: scoped.scope.machines.map((report) => report.machine.nodeId), omitted: scoped.scope.omittedMachines };
}

const optional = (value: object | null): Json => value as Json;

/** The TypeScript answer for one case of each section. */
const RULES: Readonly<Record<string, (input: never) => Json>> = {
  constants: (input: { readonly constant: string }) => CONSTANTS[input.constant] ?? null,
  followUpMode: (input: { cardMode: InputModeKnown | null; behavior: FollowUpBehaviorSetting | null; running: boolean; alternateModifier: boolean }) =>
    followUpModeOf(input.cardMode === null ? null : { followUpMode: input.cardMode }, {
      followUpBehavior: input.behavior ?? undefined,
      running: input.running,
      alternateModifier: input.alternateModifier,
    }),
  machineInterest: (input: { readonly levels: readonly ElevatedMachineInterest[]; readonly hidden: boolean }) =>
    foldMachineInterest(input.levels, { hidden: input.hidden }),
  approvalKind: (input: { readonly kind: string }) => approvalRequestKind(input.kind),
  artifactPin: (input: { readonly versions: readonly { readonly version: number; readonly pinned: boolean }[]; readonly version: number; readonly connected: boolean }) =>
    optional(artifactPinToggle(input.versions, input.version, input.connected)),
  runStatus: (input: { readonly status: string; readonly dispatchFailed: boolean }) =>
    optional(runStatusPresentation(input.status, input.dispatchFailed)),
  threadSearch: (input: { readonly text: string; readonly query: string }) => findThreadSearchOccurrences(input.text, input.query),
  composerTrigger: (input: { readonly text: string; readonly cursor: number }) => optional(detectComposerTrigger(input.text, input.cursor)),
  composerFileLink: (input: { readonly path: string }) => serializeComposerFileLink(input.path),
  replayGapMerge: (input: { readonly held: ReplayGap | null; readonly next: ReplayGap | null }) => optional(mergeReplayGap(input.held, input.next)),
  replayGapAdvance: (input: { gap: ReplayGap | null; lineSeqs: readonly number[]; hasMore: boolean; nextBeforeSeq: number | null }) =>
    optional(advanceReplayGap(input.gap, input.lineSeqs.map((seq) => ({ seq })), input.hasMore, input.nextBeforeSeq ?? undefined)),
  remoteThreadIdEncode: (input: { readonly nodeId: string; readonly threadId: string }) => encodeRemoteMachineThreadId(input.nodeId, input.threadId),
  remoteThreadIdDecode: (input: { readonly id: string }) => optional(decodeRemoteMachineThreadId(input.id)),
  launcherOwner,
  childWake: (input: { readonly text: string }) => childWake(input.text),
  remoteReports: (input: { readonly text: string }) => optional(parseRemoteReports(input.text)),
  prWatchWake: (input: { readonly text: string }) => prWatchWake(input.text),
  usageLimitRecovery: (input: { readonly lines: readonly LogLine[] }) =>
    optional(usageLimitRecovery(input.lines.reduce(applyQueueFoldLine, emptyFold()).openRequests, input.lines)),
  usageLedgerScope: (input: { readonly value: unknown }) => usageLedgerScope(input.value),
  pullRequestQuery: (input: { readonly query: string }) => pullRequestQuery(input.query),
  remoteCommandTypes: (input: { readonly table: string }) => [...(COMMAND_TABLES[input.table] ?? [])].sort(),
  remoteOutdatedError: (input: { readonly kind: string; readonly machine: MachineRef }) => optional(OUTDATED_ERRORS[input.kind]?.(input.machine) ?? null),
  markdownFrontmatter: (input: { readonly markdown: string }) => maskMarkdownFrontmatter(input.markdown),
  markdownFileLink: (input: { readonly href: string }) => optional(parseMarkdownFileLink(input.href)),
  codexArtifactTemplate: (input: { readonly attributes: Readonly<Record<string, string>> }) => codexTemplate(input.attributes),
  terminalFrame: (input: { readonly hex: string }) => terminalFrame(input.hex),
  reconnectBackoff: backoffDelays,
};

const answers = await replaySharedGolden("tests/fixtures/client-rules.json", RULES);

describe("client rule golden vectors (shared with crates/goat2-client-core)", () => {
  it.each(answers.map((a) => [a.section + " / " + a.name, a] as const))("%s", (_name, answer) => {
    expect(answer.actual).toEqual(answer.expected);
  });
});
