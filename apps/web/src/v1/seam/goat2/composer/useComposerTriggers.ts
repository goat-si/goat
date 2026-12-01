// Unified composer trigger orchestration hook (W5-S2):
// Connects trigger detection, Escape-dismiss state, live/client-local sources, keyboard routing,
// and inline chip / slash-command acceptance for GOAT 2's ThreadColumn composer.
import { useCallback, useEffect, useRef, useState } from "react";
import type { GlobalSkillEntry, ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import type {
  ServerProviderSkill,
  ServerProviderSlashCommand,
} from "../../../packages/contracts/src/server.ts";
import {
  createMentionChipAttrs,
  createModelChipAttrs,
  createSkillChipAttrs,
  createTabChipAttrs,
  createThreadChipAttrs,
} from "./composerChipNodes.tsx";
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
  type ComposerPullRequestSuggestion,
  type ComposerTriggerItem,
  type WorkspacePathSearchPort,
} from "./useComposerTriggerSources.ts";

export interface UseComposerTriggersInput {
  readonly cwd: string | null;
  readonly threadId: string | null;
  readonly providers?: ReadonlyArray<ServerProviderEntry> | null | undefined;
  readonly sideChatAvailable: boolean;
  readonly canFork: boolean;
  /** Suspended while editing a queued message, answering a dock question, or when input is disabled. */
  readonly suspended?: boolean | undefined;
  readonly editorRef: { readonly current: ComposerEditorHandle | null };
  readonly onOpenModelPicker?: (() => void) | undefined;
  readonly onForkThread?: (() => void) | undefined;
  /** Optional interaction-mode switch handler; `/plan` and `/default` appear only when both `planModeUiEnabled` and this handler are set. */
  readonly planModeUiEnabled?: boolean | undefined;
  readonly onSwitchInteractionMode?: ((mode: "plan" | "default") => void) | undefined;
  /** Optional provider driver & skills/slash commands (Web-S2, forward-compatible before Lane C/E wires probe payloads). */
  readonly providerDriver?: string | null | undefined;
  readonly providerSkills?: ReadonlyArray<ServerProviderSkill> | null | undefined;
  readonly providerSlashCommands?: ReadonlyArray<ServerProviderSlashCommand> | null | undefined;
  readonly deliveredBuiltInSkills?: ReadonlyArray<string> | null | undefined;
  /** Optional pluggable ports / overrides for testing or future WS sources. */
  readonly pathSearchPort?: WorkspacePathSearchPort | undefined;
  readonly pullRequests?: ReadonlyArray<ComposerPullRequestSuggestion> | null | undefined;
  readonly cardsOverride?: Readonly<Record<string, ThreadCard>> | null | undefined;
  readonly globalSkillsOverride?: ReadonlyArray<GlobalSkillEntry> | null | undefined;
  readonly disabledGlobalSkillsOverride?: ReadonlyArray<string> | undefined;
  readonly disabledBuiltInSkillsOverride?: ReadonlyArray<string> | undefined;
  readonly showSkillsInSlashMenuOverride?: boolean | undefined;
}

export interface UseComposerTriggersResult {
  readonly open: boolean;
  readonly trigger: EditorTriggerMatch | null;
  readonly items: ReadonlyArray<ComposerTriggerItem>;
  readonly highlightedIndex: number;
  readonly setHighlightedIndex: (index: number) => void;
  readonly isLoading: boolean;
  readonly emptyMessage: string;
  readonly onTriggerEvent: (event: ComposerTriggerEditorEvent) => void;
  readonly onEditorKeyDown: (event: KeyboardEvent) => boolean;
  readonly selectItem: (item: ComposerTriggerItem) => void;
  readonly dismiss: () => void;
}

export function useComposerTriggers(input: UseComposerTriggersInput): UseComposerTriggersResult {
  const {
    cwd,
    threadId,
    providers,
    sideChatAvailable,
    canFork,
    suspended = false,
    editorRef,
    onOpenModelPicker,
    onForkThread,
    planModeUiEnabled = false,
    onSwitchInteractionMode,
    providerDriver,
    providerSkills,
    providerSlashCommands,
    deliveredBuiltInSkills,
    pathSearchPort,
    pullRequests,
    cardsOverride,
    globalSkillsOverride,
    disabledGlobalSkillsOverride,
    disabledBuiltInSkillsOverride,
    showSkillsInSlashMenuOverride,
  } = input;

  const triggerState = useComposerTriggerState<EditorTriggerMatch>(null);
  const activeTrigger = suspended ? null : triggerState.trigger;
  const open = activeTrigger !== null;

  const effectivePlanModeUiEnabled = Boolean(planModeUiEnabled && onSwitchInteractionMode);

  const { items, isLoading, emptyMessage } = useComposerTriggerSources({
    trigger: activeTrigger,
    cwd,
    threadId,
    providers,
    sideChatAvailable,
    canFork,
    planModeUiEnabled: effectivePlanModeUiEnabled,
    ...(providerDriver !== undefined ? { providerDriver } : {}),
    ...(providerSkills !== undefined ? { providerSkills } : {}),
    ...(providerSlashCommands !== undefined ? { providerSlashCommands } : {}),
    ...(deliveredBuiltInSkills !== undefined ? { deliveredBuiltInSkills } : {}),
    ...(pathSearchPort ? { pathSearchPort } : {}),
    ...(pullRequests !== undefined ? { pullRequests } : {}),
    ...(cardsOverride !== undefined ? { cardsOverride } : {}),
    ...(globalSkillsOverride !== undefined ? { globalSkillsOverride } : {}),
    ...(disabledGlobalSkillsOverride !== undefined ? { disabledGlobalSkillsOverride } : {}),
    ...(disabledBuiltInSkillsOverride !== undefined ? { disabledBuiltInSkillsOverride } : {}),
    ...(showSkillsInSlashMenuOverride !== undefined ? { showSkillsInSlashMenuOverride } : {}),
  });

  const [highlightedIndex, setHighlightedIndex] = useState(0);

  // Reset trigger on thread switch or when composer becomes suspended.
  useEffect(() => {
    triggerState.resetTrigger(null);
    setHighlightedIndex(0);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- reset active trigger only on thread switch or suspend toggle
  }, [threadId, suspended]);

  // Reset highlight to 0 when trigger kind or query changes, and clamp when item count shrinks.
  const triggerKey = activeTrigger
    ? `${activeTrigger.kind}:${activeTrigger.pmFrom}:${activeTrigger.query}`
    : "";
  useEffect(() => {
    setHighlightedIndex(0);
  }, [triggerKey]);

  useEffect(() => {
    setHighlightedIndex((prev) => {
      if (items.length === 0) return 0;
      return prev >= items.length ? items.length - 1 : prev < 0 ? 0 : prev;
    });
  }, [items.length]);

  const stateRef = useRef({
    suspended,
    open,
    activeTrigger,
    items,
    highlightedIndex,
    onOpenModelPicker,
    onForkThread,
    onSwitchInteractionMode,
  });
  stateRef.current = {
    suspended,
    open,
    activeTrigger,
    items,
    highlightedIndex,
    onOpenModelPicker,
    onForkThread,
    onSwitchInteractionMode,
  };

  const selectItem = useCallback(
    (item: ComposerTriggerItem) => {
      const current = triggerState.getActiveTrigger() ?? stateRef.current.activeTrigger;
      if (!current) return;
      const editor = editorRef.current;

      switch (item.kind) {
        case "path":
          editor?.replaceTriggerWithChip(current, {
            type: "composer-mention",
            attrs: createMentionChipAttrs(item.path, item.pathKind),
          });
          break;
        case "skill":
          editor?.replaceTriggerWithChip(current, {
            type: "composer-skill",
            attrs: createSkillChipAttrs(item.name, item.displayName),
          });
          break;
        case "model":
          editor?.replaceTriggerWithChip(current, {
            type: "composer-model",
            attrs: createModelChipAttrs(item.instanceId, item.model, item.label),
          });
          break;
        case "tab":
          editor?.replaceTriggerWithChip(current, {
            type: "composer-tab",
            attrs: createTabChipAttrs(item.tabId, item.title, item.url),
          });
          break;
        case "thread":
          editor?.replaceTriggerWithChip(current, {
            type: "composer-thread",
            attrs: createThreadChipAttrs(item.threadId, item.title),
          });
          break;
        case "pull-request":
          editor?.replaceTriggerWithChip(current, {
            type: "composer-tab",
            attrs: createTabChipAttrs(`pr-${item.number}`, `#${item.number} ${item.title}`, item.url),
          });
          break;
        case "provider-slash-command":
          editor?.replaceTriggerWithText(current, `/${item.command.name}`, { appendSpace: true });
          break;
        case "slash-command":
          if (item.command === "side") {
            editor?.replaceTriggerWithText(current, "/side", { appendSpace: true });
          } else if (item.command === "model") {
            editor?.clearTrigger(current);
            stateRef.current.onOpenModelPicker?.();
          } else if (item.command === "fork") {
            editor?.clearTrigger(current);
            stateRef.current.onForkThread?.();
          } else if (item.command === "plan" || item.command === "default") {
            editor?.clearTrigger(current);
            stateRef.current.onSwitchInteractionMode?.(item.command);
          }
          break;
      }

      triggerState.resetTrigger(null);
      setHighlightedIndex(0);
    },
    [editorRef, triggerState],
  );

  const dismiss = useCallback(() => {
    const current = triggerState.getActiveTrigger() ?? stateRef.current.activeTrigger;
    triggerState.dismissTrigger(current);
  }, [triggerState]);

  const onTriggerEvent = useCallback(
    (event: ComposerTriggerEditorEvent) => {
      if (stateRef.current.suspended) {
        triggerState.resetTrigger(null);
        return;
      }
      if (event.type === "edit") {
        triggerState.onEdit(event.trigger);
      } else if (event.type === "caret") {
        triggerState.onCaretMove(event.trigger);
      } else {
        triggerState.resetTrigger(event.trigger);
      }
    },
    [triggerState],
  );

  const onEditorKeyDown = useCallback(
    (event: KeyboardEvent): boolean => {
      const s = stateRef.current;
      const liveTrigger = triggerState.getActiveTrigger();
      const isOpen = !s.suspended && liveTrigger !== null;
      const action = routeTriggerMenuKeyDown({
        open: isOpen,
        event,
        itemCount: s.items.length,
        highlightedIndex: s.highlightedIndex,
      });
      if (!action) return false;

      event.preventDefault();
      event.stopPropagation();

      if (action.type === "dismiss") {
        triggerState.dismissTrigger(liveTrigger);
        return true;
      }
      if (action.type === "highlight") {
        setHighlightedIndex(action.nextIndex);
        return true;
      }
      if (action.type === "accept") {
        const chosen = s.items[action.index];
        if (chosen) {
          selectItem(chosen);
        }
        return true;
      }
      return false;
    },
    [selectItem, triggerState],
  );

  return {
    open,
    trigger: activeTrigger,
    items,
    highlightedIndex,
    setHighlightedIndex,
    isLoading,
    emptyMessage,
    onTriggerEvent,
    onEditorKeyDown,
    selectItem,
    dismiss,
  };
}
