// Unified composer trigger orchestration hook (W5-S2):
// Connects trigger detection, Escape-dismiss state, live/client-local sources, keyboard routing,
// and inline chip / slash-command acceptance for GOAT 2's ThreadColumn composer.
import { useEffect, useRef, useState } from "react";
import { useRenderPhase } from "../lib/renderPhase.ts";
import type { GlobalSkillEntry, ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import type {
  ServerProviderSkill,
  ServerProviderSlashCommand,
} from "@goat2/contracts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import {
  createAppChipAttrs,
  createBotChipAttrs,
  createCapabilityChipAttrs,
  createMentionChipAttrs,
  createModelChipAttrs,
  createSkillChipAttrs,
  createTabChipAttrs,
  createThreadChipAttrs,
} from "./composerChipNodes.tsx";
import {
  buildComposerStatusSnapshot,
  closeComposerStatusSheet,
  composerStatusScopeKey,
  hasOpenComposerStatusSheet,
  openComposerStatusSheet,
  type ComposerStatusSnapshot,
} from "./composerStatusSheet.ts";
import type { ComposerSkillEntry, ComputerUseTargets } from "@goat2/client";
import { parseMentionQuery } from "./mentionSections.ts";
import { isTriggerAtPromptStart } from "./composerSkillSlashSources.ts";
import { isPinShortcut, togglePinnedSkill, type PinnedSkill } from "./pinnedSkills.ts";
import { recordMentionPick } from "./mentionUsageStore.ts";
import type {
  ComposerEditorHandle,
  ComposerTriggerEditorEvent,
} from "./ComposerPromptEditor.tsx";
import {
  routeTriggerMenuKeyDown,
  useComposerTriggerState,
  type EditorTriggerMatch,
} from "./composerTriggerEngine.ts";
import {
  useComposerTriggerSources,
  normalizePathSearchQuery,
  type ComposerPullRequestSuggestion,
  type ComposerPullRequestPort,
  type ComposerTriggerItem,
  type PullRequestSearchScope,
  type WorkspacePathSearchPort,
} from "./useComposerTriggerSources.ts";
import type { ComposerPathSearchTarget } from "./composerUnifiedMentions.ts";

export function isPathSuggestionCurrent(target: ComposerPathSearchTarget | null | undefined, trigger: EditorTriggerMatch | null, cwd: string | null): boolean {
  if (!target || trigger?.kind !== "path") return false;
  const parsed = parseMentionQuery(trigger.query);
  return (parsed.prefix === null || parsed.prefix === "file") && target.cwd === cwd && target.query === normalizePathSearchQuery(parsed.query);
}

export interface UseComposerTriggersInput {
  readonly cwd: string | null;
  readonly pullRequestCwd?: string | null | undefined;
  readonly remoteThread?: boolean | undefined;
  readonly pullRequestScope?: PullRequestSearchScope | undefined;
  readonly threadId: string | null;
  readonly providers?: ReadonlyArray<ServerProviderEntry> | null | undefined;
  readonly sideChatAvailable: boolean;
  readonly canFork: boolean;
  readonly canClear?: boolean | undefined;
  /** /board: the thread has a board panel to open; onOpenBoard opens it. */
  readonly boardAvailable?: boolean | undefined;
  readonly interactionModeEnabled?: boolean | undefined;
  readonly onInteractionModeChange?: ((mode: "plan" | "default") => void) | undefined;
  /** Suspended while editing a queued message, answering a dock question, or when input is disabled. */
  readonly suspended?: boolean | undefined;
  /** The draft goes where no file, skill or command of this machine is: only GOAT's own /model is offered. */
  readonly modelCommandOnly?: boolean | undefined;
  readonly editorRef: { readonly current: ComposerEditorHandle | null };
  readonly onOpenModelPicker?: (() => void) | undefined;
  readonly onForkThread?: (() => void) | undefined;
  readonly onClearSession?: (() => void) | undefined;
  readonly onOpenBoard?: (() => void) | undefined;
  /** Bot chat: a bot picked at the start of the message becomes its recipient. Absent, every bot pick is a chip. */
  readonly onAddressBot?: ((bot: { readonly botId: string; readonly name: string }) => void) | undefined;
  readonly onOpenComputerUseSettings?: ((settingsAction?: string) => void) | undefined;
  readonly onOpenStatusSheet?: ((snapshot: ComposerStatusSnapshot) => void) | undefined;
  readonly statusSnapshotOverride?: Partial<ComposerStatusSnapshot> | null | undefined;
  /** Optional provider driver & skills/slash commands (Web-S2, forward-compatible before Lane C/E wires probe payloads). */
  readonly providerDriver?: string | null | undefined;
  readonly providerSkills?: ReadonlyArray<ServerProviderSkill> | null | undefined;
  readonly providerSlashCommands?: ReadonlyArray<ServerProviderSlashCommand> | null | undefined;
  readonly compactSlashCommandAvailable?: boolean | undefined;
  readonly deliveredBuiltInSkills?: ReadonlyArray<string> | null | undefined;
  /** Optional pluggable ports / overrides for testing or future WS sources. */
  readonly pathSearchPort?: WorkspacePathSearchPort | undefined;
  readonly pullRequests?: ReadonlyArray<ComposerPullRequestSuggestion> | null | undefined;
  readonly pullRequestPort?: ComposerPullRequestPort | undefined;
  readonly cardsOverride?: Readonly<Record<string, ThreadCard>> | null | undefined;
  readonly globalSkillsOverride?: ReadonlyArray<GlobalSkillEntry> | null | undefined;
  readonly composerSkillsOverride?: ReadonlyArray<ComposerSkillEntry> | null | undefined;
  readonly computerUseTargetsOverride?: ComputerUseTargets | null | undefined;
  readonly disabledGlobalSkillsOverride?: ReadonlyArray<string> | undefined;
  readonly disabledBuiltInSkillsOverride?: ReadonlyArray<string> | undefined;
  readonly showSkillsInSlashMenuOverride?: boolean | undefined;
}

export interface UseComposerTriggersResult {
  readonly issueSearchAvailable: boolean;
  readonly open: boolean;
  readonly trigger: EditorTriggerMatch | null;
  readonly items: ReadonlyArray<ComposerTriggerItem>;
  readonly highlightedIndex: number;
  readonly setHighlightedIndex: (index: number) => void;
  readonly isLoading: boolean;
  readonly emptyMessage: string;
  readonly errorText?: string | undefined;
  readonly onRetrySearch?: (() => void) | undefined;
  /** The pinned skills this thread offers, for the composer footer. */
  readonly pinnedSkills: ReadonlyArray<PinnedSkill>;
  readonly onTriggerEvent: (event: ComposerTriggerEditorEvent) => void;
  readonly onEditorKeyDown: (event: KeyboardEvent) => boolean;
  readonly selectItem: (item: ComposerTriggerItem) => void;
  readonly dismiss: () => void;
}

const EMPTY_EXPANDED_HARNESSES: ReadonlySet<string> = new Set();

export function useComposerTriggers(input: UseComposerTriggersInput): UseComposerTriggersResult {
  const {
    cwd,
    pullRequestCwd,
    remoteThread = false,
    pullRequestScope,
    threadId,
    providers,
    sideChatAvailable,
    canFork,
    canClear,
    boardAvailable,
    interactionModeEnabled,
    onInteractionModeChange,
    suspended = false,
    modelCommandOnly = false,
    editorRef,
    onOpenModelPicker,
    onForkThread,
    onClearSession,
    onOpenBoard,
    onAddressBot,
    onOpenComputerUseSettings,
    onOpenStatusSheet,
    statusSnapshotOverride,
    providerDriver,
    providerSkills,
    providerSlashCommands,
    compactSlashCommandAvailable,
    deliveredBuiltInSkills,
    pathSearchPort,
    pullRequests,
    pullRequestPort,
    cardsOverride,
    globalSkillsOverride,
    composerSkillsOverride,
    computerUseTargetsOverride,
    disabledGlobalSkillsOverride,
    disabledBuiltInSkillsOverride,
    showSkillsInSlashMenuOverride,
  } = input;

  const client = useOptionalHostClient();
  const triggerState = useComposerTriggerState<EditorTriggerMatch>(null);
  const activeTrigger = suspended ? null : triggerState.trigger;
  const open = activeTrigger !== null;

  const [expandedOtherHarnesses, setExpandedOtherHarnesses] = useState<ReadonlySet<string>>(
    () => EMPTY_EXPANDED_HARNESSES,
  );

  const { items: sourceItems, itemsStaleForQuery, isLoading, emptyMessage, errorText, onRetrySearch, issueSearchAvailable, pinnedSkills } = useComposerTriggerSources({
    trigger: activeTrigger,
    cwd,
    pullRequestCwd,
    remoteThread,
    ...(pullRequestScope !== undefined ? { pullRequestScope } : {}),
    threadId,
    providers,
    sideChatAvailable,
    canFork,
    ...(canClear !== undefined ? { canClear } : {}),
    ...(boardAvailable !== undefined ? { boardAvailable } : {}),
    interactionModeEnabled,
    expandedOtherHarnesses,
    ...(providerDriver !== undefined ? { providerDriver } : {}),
    ...(providerSkills !== undefined ? { providerSkills } : {}),
    ...(providerSlashCommands !== undefined ? { providerSlashCommands } : {}),
    ...(compactSlashCommandAvailable !== undefined ? { compactSlashCommandAvailable } : {}),
    ...(deliveredBuiltInSkills !== undefined ? { deliveredBuiltInSkills } : {}),
    ...(pathSearchPort ? { pathSearchPort } : {}),
    ...(pullRequests !== undefined ? { pullRequests } : {}),
    ...(pullRequestPort ? { pullRequestPort } : {}),
    ...(cardsOverride !== undefined ? { cardsOverride } : {}),
    ...(globalSkillsOverride !== undefined ? { globalSkillsOverride } : {}),
    ...(composerSkillsOverride !== undefined ? { composerSkillsOverride } : {}),
    ...(computerUseTargetsOverride !== undefined ? { computerUseTargetsOverride } : {}),
    ...(disabledGlobalSkillsOverride !== undefined ? { disabledGlobalSkillsOverride } : {}),
    ...(disabledBuiltInSkillsOverride !== undefined ? { disabledBuiltInSkillsOverride } : {}),
    ...(showSkillsInSlashMenuOverride !== undefined ? { showSkillsInSlashMenuOverride } : {}),
  });

  const items = modelCommandOnly ? sourceItems.filter((item) => item.kind === "slash-command" && item.command === "model") : sourceItems;

  const triggerKey = activeTrigger
    ? `${activeTrigger.kind}:${activeTrigger.pmFrom}:${activeTrigger.query}`
    : "";
  const highlightScopeKey = `${triggerKey}:${itemsStaleForQuery ? "stale" : "fresh"}`;
  const hasRetryAction = Boolean(errorText && onRetrySearch);
  const [highlightTarget, setHighlightTarget] = useState<
    | { readonly kind: "item"; readonly id: string; readonly key: string }
    | { readonly kind: "retry"; readonly key: string }
    | null
  >(null);
  const setHighlightedIndex = (index: number) => {
    // Hover over retained stale PR rows must not arm Enter/Tab insertion; explicit click or arrow keys still work.
    if (itemsStaleForQuery) return;
    if (index < 0) {
      setHighlightTarget(null);
      return;
    }
    if (hasRetryAction && index === items.length) {
      setHighlightTarget({ kind: "retry", key: highlightScopeKey });
      return;
    }
    const item = items[index];
    if (item) setHighlightTarget({ kind: "item", id: item.id, key: highlightScopeKey });
  };
  const effectiveHighlight = highlightTarget?.key === highlightScopeKey ? highlightTarget : null;
  const highlightedIndex =
    items.length === 0
      ? hasRetryAction && !isLoading && effectiveHighlight?.kind === "retry"
        ? 0
        : -1
      : effectiveHighlight?.kind === "retry"
        ? hasRetryAction && !isLoading
          ? items.length
          : itemsStaleForQuery
            ? -1
            : 0
        : effectiveHighlight?.kind === "item"
          ? items.findIndex((item) => item.id === effectiveHighlight.id)
          : itemsStaleForQuery
            ? -1
            : 0;

  // Reset trigger and ephemeral status sheet on thread switch or when composer becomes suspended.
  useEffect(() => {
    const clientSnap = client?.getSnapshot();
    const activeCard = threadId
      ? (cardsOverride?.[threadId] ?? clientSnap?.state?.cards?.[threadId] ?? null)
      : null;
    const scopeKey = composerStatusScopeKey(threadId, activeCard?.kind === "bot");
    triggerState.resetTrigger(null);
    setHighlightTarget(null);
    setExpandedOtherHarnesses((prev) => (prev.size === 0 ? prev : EMPTY_EXPANDED_HARNESSES));
    if (suspended) {
      closeComposerStatusSheet(scopeKey);
    }
    return () => {
      closeComposerStatusSheet(scopeKey);
    };
    // Deps on purpose: reset the active trigger only on a thread switch or a suspend toggle.
  }, [threadId, suspended]);

  // A new trigger kind or query drops the expanded skill groups and the highlight, during the render that sees it.
  const [settledTriggerKey, setSettledTriggerKey] = useState(triggerKey);
  if (settledTriggerKey !== triggerKey) {
    setSettledTriggerKey(triggerKey);
    setHighlightTarget(null);
    setExpandedOtherHarnesses((prev) => (prev.size === 0 ? prev : EMPTY_EXPANDED_HARNESSES));
  }
  // A highlighted retry row whose retry went away (or is loading), or an item highlight over an empty list, is let go
  // for good, so the highlight does not jump back when the row returns.
  if (
    highlightTarget !== null &&
    (highlightTarget.kind === "retry" ? !(hasRetryAction && !isLoading) : items.length === 0)
  ) {
    setHighlightTarget(null);
  }

  const sectionStarts: number[] = [];
  for (let i = 0; i < items.length; i += 1) {
    const cur = items[i];
    const prev = i > 0 ? items[i - 1] : undefined;
    if (cur && (!prev || prev.category !== cur.category)) {
      sectionStarts.push(i);
    }
  }

  const stateRef = useRef({
    client,
    threadId,
    cwd,
    providers,
    cardsOverride,
    suspended,
    open,
    activeTrigger,
    highlightScopeKey,
    items,
    itemsStaleForQuery,
    sectionStarts,
    highlightedIndex,
    hasRetryAction,
    isLoading,
    onRetrySearch,
    onOpenModelPicker,
    onForkThread,
    onClearSession,
    onOpenBoard,
    onAddressBot,
    onInteractionModeChange,
    onOpenComputerUseSettings,
    onOpenStatusSheet,
    statusSnapshotOverride,
  });
  // Written during render, as before this hook compiled: selectItem compares against the rendered items (a
  // discarded render's items included), which a commit-time write would change.
  useRenderPhase(() => {
    stateRef.current = {
      client,
      threadId,
      cwd,
      providers,
      cardsOverride,
      suspended,
      open,
      activeTrigger,
      highlightScopeKey,
      items,
      itemsStaleForQuery,
      sectionStarts,
      highlightedIndex,
      hasRetryAction,
      isLoading,
      onRetrySearch,
      onOpenModelPicker,
      onForkThread,
      onClearSession,
      onOpenBoard,
      onAddressBot,
      onInteractionModeChange,
      onOpenComputerUseSettings,
      onOpenStatusSheet,
      statusSnapshotOverride,
    };
  });

  const selectItem = (item: ComposerTriggerItem) => {
    const current = triggerState.getActiveTrigger() ?? stateRef.current.activeTrigger;
    if (!current) return;
    const editor = editorRef.current;
    const latchQuery =
      current.kind === "path" ? parseMentionQuery(current.query).query : current.query;

    switch (item.kind) {
      case "skill-harness-group":
        setExpandedOtherHarnesses((prev) => {
          const next = new Set(prev);
          if (next.has(item.harness)) {
            next.delete(item.harness);
          } else {
            next.add(item.harness);
          }
          return next;
        });
        return;
      case "category":
        // Category row inserts its type prefix without a trailing space so the menu stays open narrowed.
        editor?.replaceTriggerWithText(current, item.prefix, {
          appendSpace: false,
          keepTriggerOpen: true,
        });
        setHighlightTarget(null);
        return;
      case "cua-notice":
        editor?.clearTrigger(current);
        stateRef.current.onOpenComputerUseSettings?.(item.settingsAction);
        break;
      case "capability":
        recordMentionPick(item.id, latchQuery);
        editor?.replaceTriggerWithChip(current, {
          type: "composer-capability",
          attrs: createCapabilityChipAttrs(item.capability),
        });
        break;
      case "app":
        recordMentionPick(item.id, latchQuery);
        editor?.replaceTriggerWithChip(current, {
          type: "composer-app",
          attrs: createAppChipAttrs(item.bundleId, item.name, null, {
            bundlePath: item.bundlePath,
            iconUrl: item.iconUrl,
          }),
        });
        break;
      case "window":
        recordMentionPick(item.id, latchQuery);
        editor?.replaceTriggerWithChip(current, {
          type: "composer-app",
          attrs: createAppChipAttrs(
            item.bundleId,
            item.appName,
            {
              windowId: item.windowId,
              title: item.windowTitle,
            },
            {
              bundlePath: item.bundlePath,
              iconUrl: item.iconUrl,
            },
          ),
        });
        break;
      case "path":
        if (item.searchTarget !== undefined && (!isPathSuggestionCurrent(item.searchTarget, current, stateRef.current.cwd) ||
            !stateRef.current.items.some((row) => row.kind === "path" && row.searchTarget === item.searchTarget && row.path === item.path))) return;
        recordMentionPick(item.id, latchQuery);
        editor?.replaceTriggerWithChip(current, {
          type: "composer-mention",
          attrs: createMentionChipAttrs(item.path, item.pathKind),
        });
        break;
      case "skill":
        recordMentionPick(item.id, latchQuery);
        editor?.replaceTriggerWithChip(current, {
          type: "composer-skill",
          attrs: createSkillChipAttrs(item.name, item.displayName),
        });
        break;
      case "model":
        recordMentionPick(item.id, latchQuery);
        editor?.replaceTriggerWithChip(current, {
          type: "composer-model",
          attrs: createModelChipAttrs(item.instanceId, item.model, item.label),
        });
        break;
      case "tab":
        recordMentionPick(item.id, latchQuery);
        editor?.replaceTriggerWithChip(current, {
          type: "composer-tab",
          attrs: createTabChipAttrs(item.tabId, item.title, item.url),
        });
        break;
      case "bot": {
        recordMentionPick(item.id, latchQuery);
        // At the start of a bot chat's message the bot is who it goes to; anywhere else it is only named.
        const address = stateRef.current.onAddressBot;
        if (address && isTriggerAtPromptStart(current)) {
          editor?.clearTrigger(current);
          address({ botId: item.botId, name: item.label });
          break;
        }
        editor?.replaceTriggerWithChip(current, {
          type: "composer-bot",
          attrs: createBotChipAttrs({ botId: item.botId, threadId: item.threadId, name: item.label }),
        });
        break;
      }
      case "thread":
        recordMentionPick(item.id, latchQuery);
        editor?.replaceTriggerWithChip(current, {
          type: "composer-thread",
          attrs: createThreadChipAttrs(item.threadId, item.title, item.machine ?? item.host),
        });
        break;
      case "issue":
        if (current.kind !== "pull-request" || !stateRef.current.items.includes(item)) return;
        editor?.replaceTriggerWithChip(current, { type: "composer-tab", attrs: createTabChipAttrs(`issue-${item.number}`, `#${item.number} ${item.title}`, item.url) });
        break;
      case "pull-request":
        if (current.kind !== "pull-request" || !stateRef.current.items.includes(item)) return;
        editor?.replaceTriggerWithChip(current, {
          type: "composer-tab",
          attrs: createTabChipAttrs(`pr-${item.number}`, `#${item.number} ${item.title}`, item.url, {
            isPullRequest: true,
          }),
        });
        break;
      case "provider-slash-command":
        editor?.replaceTriggerWithText(current, `/${item.command.name}`, { appendSpace: true });
        break;
      case "slash-command":
        if (item.command === "plan" || item.command === "default") {
          editor?.clearTrigger(current);
          stateRef.current.onInteractionModeChange?.(item.command);
        } else if (item.command === "side") {
          editor?.replaceTriggerWithText(current, "/side", { appendSpace: true });
        } else if (item.command === "model") {
          editor?.clearTrigger(current);
          stateRef.current.onOpenModelPicker?.();
        } else if (item.command === "fork") {
          editor?.clearTrigger(current);
          stateRef.current.onForkThread?.();
        } else if (item.command === "secret") {
          editor?.clearTrigger(current);
          editor?.openAddSecret?.();
        } else if (item.command === "board") {
          editor?.clearTrigger(current);
          stateRef.current.onOpenBoard?.();
        } else if (item.command === "clear") {
          editor?.clearTrigger(current);
          stateRef.current.onClearSession?.();
        } else if (item.command === "status") {
          editor?.clearTrigger(current);
          const s = stateRef.current;
          const clientSnap = s.client?.getSnapshot();
          const card = s.threadId
            ? (s.cardsOverride?.[s.threadId] ?? clientSnap?.state?.cards?.[s.threadId] ?? null)
            : null;
          const liveUsage = s.threadId
            ? (clientSnap?.state?.threads?.[s.threadId]?.usage?.usage ?? card?.contextUsage ?? null)
            : (card?.contextUsage ?? null);
          const snapshot = buildComposerStatusSnapshot({
            threadId: s.threadId,
            cwd: s.cwd,
            providers: s.providers,
            card,
            contextUsage: liveUsage,
            connection: clientSnap?.connection ?? null,
            demo: clientSnap?.demo ?? null,
            override: s.statusSnapshotOverride,
          });
          openComposerStatusSheet(
            composerStatusScopeKey(s.threadId, card?.kind === "bot"),
            snapshot,
          );
          s.onOpenStatusSheet?.(snapshot);
        }
        break;
    }

    triggerState.resetTrigger(null);
    setHighlightTarget(null);
    setExpandedOtherHarnesses((prev) => (prev.size === 0 ? prev : EMPTY_EXPANDED_HARNESSES));
  };

  const dismiss = () => {
    const current = triggerState.getActiveTrigger() ?? stateRef.current.activeTrigger;
    triggerState.dismissTrigger(current);
    setExpandedOtherHarnesses((prev) => (prev.size === 0 ? prev : EMPTY_EXPANDED_HARNESSES));
  };

  const onTriggerEvent = (event: ComposerTriggerEditorEvent) => {
    if (stateRef.current.suspended) {
      triggerState.resetTrigger(null);
      return;
    }
    const { trigger } = event;
    const offered = !modelCommandOnly || (trigger?.kind === "slash-command" && "model".startsWith(trigger.query.toLowerCase())) ? trigger : null;
    if (event.type === "edit") {
      triggerState.onEdit(offered);
    } else if (event.type === "caret") {
      triggerState.onCaretMove(offered);
    } else {
      triggerState.resetTrigger(offered);
    }
  };

  const onEditorKeyDown = (event: KeyboardEvent): boolean => {
    const s = stateRef.current;
    const liveTrigger = triggerState.getActiveTrigger();
    // The trigger machine updates synchronously, but menu items belong to the last React render.
    // Never accept (Enter/Tab) an old suggestion for a query (or token) the user has already changed.
    // Escape and arrows follow the live trigger, as in GOAT 1 (composerCommandKey.ts:218-238).
    const liveOpen = !s.suspended && liveTrigger !== null;
    const renderedIsLive = liveOpen && s.open && s.activeTrigger !== null &&
      liveTrigger.kind === s.activeTrigger.kind && liveTrigger.query === s.activeTrigger.query &&
      liveTrigger.pmFrom === s.activeTrigger.pmFrom && liveTrigger.pmTo === s.activeTrigger.pmTo;
    const selected = s.items[s.highlightedIndex];
    const stalePathSelection = liveTrigger?.kind === "path" && selected?.kind === "path";
    const isOpen = event.key === "Enter" || event.key === "Tab" ? renderedIsLive || (liveOpen && stalePathSelection) : liveOpen;
    if (
      !isOpen &&
      event.key === "Escape" &&
      !event.isComposing &&
      !event.metaKey &&
      !event.ctrlKey &&
      !event.altKey &&
      !event.shiftKey
    ) {
      const clientSnap = s.client?.getSnapshot();
      const card = s.threadId
        ? (s.cardsOverride?.[s.threadId] ?? clientSnap?.state?.cards?.[s.threadId] ?? null)
        : null;
      const scopeKey = composerStatusScopeKey(s.threadId, card?.kind === "bot");
      if (hasOpenComposerStatusSheet(scopeKey)) {
        event.preventDefault();
        event.stopPropagation();
        closeComposerStatusSheet(scopeKey);
        return true;
      }
    }
    // Alt+P pins or unpins the highlighted skill. By key code: Option+P types a letter on macOS.
    const highlighted = renderedIsLive ? s.items[s.highlightedIndex] : undefined;
    if (isOpen && highlighted?.kind === "skill" && isPinShortcut(event)) {
      event.preventDefault();
      event.stopPropagation();
      if (!event.repeat) togglePinnedSkill(highlighted);
      return true;
    }
    const retryNavigable = s.hasRetryAction && !s.isLoading;
    const action = routeTriggerMenuKeyDown({
      open: isOpen,
      event,
      itemCount: s.items.length,
      highlightedIndex: s.highlightedIndex,
      sectionStarts: s.sectionStarts,
      hasRetryAction: retryNavigable,
      requireExplicitSelection: s.itemsStaleForQuery || (liveTrigger?.kind === "pull-request" && s.highlightedIndex < 0),
    });
    if (!action) return false;

    event.preventDefault();
    event.stopPropagation();

    if (action.type === "dismiss") {
      triggerState.dismissTrigger(liveTrigger);
      return true;
    }
    if (action.type === "highlight") {
      if (action.nextIndex < 0) {
        setHighlightTarget(null);
      } else if (retryNavigable && action.nextIndex === s.items.length) {
        setHighlightTarget({ kind: "retry", key: s.highlightScopeKey });
      } else {
        const item = s.items[action.nextIndex];
        if (item) setHighlightTarget({ kind: "item", id: item.id, key: s.highlightScopeKey });
      }
      return true;
    }
    if (action.type === "retry") {
      if (!s.isLoading && s.onRetrySearch) {
        setHighlightTarget(null);
        s.onRetrySearch();
      }
      return true;
    }
    if (action.type === "accept") {
      if (!renderedIsLive) return true;
      const chosen = s.items[action.index];
      if (chosen) {
        selectItem(chosen);
      }
      return true;
    }
    return false;
  };

  return {
    issueSearchAvailable,
    open,
    trigger: activeTrigger,
    items,
    highlightedIndex,
    setHighlightedIndex,
    isLoading,
    emptyMessage,
    errorText,
    onRetrySearch,
    pinnedSkills,
    onTriggerEvent,
    onEditorKeyDown,
    selectItem,
    dismiss,
  };
}
