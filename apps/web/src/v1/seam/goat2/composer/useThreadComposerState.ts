// Unified thread composer state hook combining persistent drafts, large-paste chips,
// ArrowUp/ArrowDown sent prompt history, and Prompt Stash for GOAT 2's ThreadColumn.
import { useCallback, useEffect, useRef, useState } from "react";
import { isMacPlatform } from "../../../lib/utils";
import {
  composerDraftKeyForThread,
  getComposerDraft,
  setComposerDraft,
  transferComposerDraftInteractionMode,
  useComposerDraft,
  type ComposerInteractionMode,
} from "./composerDraftStore.ts";
import {
  getRecordedPrompts,
  mergePromptHistoryEntries,
  recordSentPrompt,
  stepPromptHistory,
  type PromptHistoryCursor,
} from "./composerPromptHistory.ts";
import {
  createLargePasteChip,
  expandComposerPayload,
  type LargePasteChip,
} from "./largePaste.ts";
import {
  usePromptStashStore,
  type PromptStashEntry,
} from "./promptStashStore.ts";
import type { ComposerEditorHandle } from "./ComposerPromptEditor.tsx";

export interface SideChatDraftAdapter {
  readonly draft: string;
  readonly setDraft: (update: string | ((current: string) => string)) => void;
}

export interface ThreadComposerState {
  readonly draft: string;
  readonly setDraft: (update: string | ((current: string) => string)) => void;
  readonly interactionMode: ComposerInteractionMode;
  readonly setInteractionMode: (mode: ComposerInteractionMode) => void;
  readonly toggleInteractionMode: () => void;
  readonly transferInteractionModeToThread: (nextThreadId: string) => void;
  readonly largePastes: ReadonlyArray<LargePasteChip>;
  readonly setLargePastes: (next: ReadonlyArray<LargePasteChip>) => void;
  readonly hasContent: boolean;
  readonly handleLargePaste: (pastedText: string) => void;
  readonly removeLargePaste: (chipId: string) => void;
  readonly expandLargePaste: (chipId: string) => void;
  readonly buildSubmitPayload: (textOverride?: string) => string;
  readonly snapshotForSend: () => { readonly text: string; readonly largePastes: ReadonlyArray<LargePasteChip> };
  readonly restoreAfterFailedSend: (snapshot: { readonly text: string; readonly largePastes: ReadonlyArray<LargePasteChip> }) => void;
  readonly clearAfterSend: (sentText: string, sentPastes?: ReadonlyArray<LargePasteChip>) => void;
  readonly recordSent: (prompt: string) => void;
  readonly navigateHistory: (direction: "backward" | "forward") => boolean;
  readonly stashEntries: ReadonlyArray<PromptStashEntry>;
  readonly stashMenuOpen: boolean;
  readonly setStashMenuOpen: (open: boolean | ((prev: boolean) => boolean)) => void;
  readonly stashShortcutLabel: string;
  readonly stashCurrentDraft: () => boolean;
  readonly restoreStashEntry: (entry: PromptStashEntry) => void;
  readonly deleteStashEntry: (entry: PromptStashEntry) => void;
}

export function useThreadComposerState(input: {
  readonly threadId: string | null;
  /** Optional explicit persistence key (e.g. `bot:${botId}`) for drafts and prompt history. */
  readonly draftKey?: string | null;
  /** Optional adapter for side-chat drafts (kept in sideChatDrafts store so closing a side tab drops its draft). */
  readonly sideChatDraft?: SideChatDraftAdapter | null;
  /** Optional timeline user prompts (oldest -> newest) merged with recorded sent history. */
  readonly timelinePrompts?: ReadonlyArray<string>;
  readonly editorRef: { readonly current: ComposerEditorHandle | null };
  /** When true (e.g. editing a queued message or answering a dock question), disable history & stash replacement. */
  readonly suspended?: boolean;
}): ThreadComposerState {
  const {
    threadId,
    draftKey: explicitDraftKey,
    sideChatDraft = null,
    timelinePrompts = [],
    editorRef,
    suspended = false,
  } = input;
  const draftKey = sideChatDraft ? null : (explicitDraftKey ?? composerDraftKeyForThread(threadId));
  const historyScopeKey = explicitDraftKey ?? threadId;
  const persisted = useComposerDraft(draftKey);
  const [sidePastes, setSidePastes] = useState<ReadonlyArray<LargePasteChip>>([]);
  const [sideInteractionMode, setSideInteractionMode] = useState<ComposerInteractionMode>("default");

  // Clear ephemeral side-chat pastes & mode when switching side chat thread.
  useEffect(() => {
    setSidePastes([]);
    setSideInteractionMode("default");
  }, [threadId]);

  const draft = sideChatDraft ? sideChatDraft.draft : persisted.text;
  const largePastes = sideChatDraft ? sidePastes : persisted.largePastes;
  const interactionMode: ComposerInteractionMode = sideChatDraft
    ? sideInteractionMode
    : persisted.interactionMode;

  const setInteractionMode = (mode: ComposerInteractionMode) => {
    if (sideChatDraft) {
      setSideInteractionMode(mode);
    } else {
      persisted.setInteractionMode(mode);
    }
  };

  const toggleInteractionMode = () => {
    if (sideChatDraft) {
      setSideInteractionMode((current) => (current === "plan" ? "default" : "plan"));
    } else {
      persisted.toggleInteractionMode();
    }
  };

  const transferInteractionModeToThread = (nextThreadId: string) => {
    if (sideChatDraft || draftKey === null || !nextThreadId) return;
    transferComposerDraftInteractionMode(draftKey, composerDraftKeyForThread(nextThreadId));
  };

  const setDraft = useCallback(
    (update: string | ((current: string) => string)) => {
      if (sideChatDraft) {
        sideChatDraft.setDraft(update);
      } else {
        persisted.setText(update);
      }
    },
    [sideChatDraft, persisted.setText],
  );

  const setLargePastes = useCallback(
    (next: ReadonlyArray<LargePasteChip>) => {
      if (sideChatDraft) {
        setSidePastes(next);
      } else {
        persisted.setDraft({ text: persisted.text, largePastes: next });
      }
    },
    [sideChatDraft, persisted.setDraft, persisted.text],
  );

  const setDraftWithPastes = useCallback(
    (nextText: string, nextPastes: ReadonlyArray<LargePasteChip>) => {
      if (sideChatDraft) {
        sideChatDraft.setDraft(nextText);
        setSidePastes(nextPastes);
      } else {
        persisted.setDraft({ text: nextText, largePastes: nextPastes });
      }
    },
    [sideChatDraft, persisted.setDraft],
  );

  const draftRef = useRef(draft);
  draftRef.current = draft;
  const pastesRef = useRef(largePastes);
  pastesRef.current = largePastes;
  const timelineRef = useRef(timelinePrompts);
  timelineRef.current = timelinePrompts;

  // Prompt history cursor (per mounted thread/bot; resets on scope switch).
  const historyCursorRef = useRef<PromptHistoryCursor | null>(null);
  useEffect(() => {
    historyCursorRef.current = null;
  }, [historyScopeKey]);

  // If the user edits text away from the recalled history entry, exit history browsing.
  useEffect(() => {
    if (historyCursorRef.current && historyCursorRef.current.recalledText !== draft) {
      historyCursorRef.current = null;
    }
  }, [draft]);

  const handleLargePaste = useCallback(
    (pastedText: string) => {
      const chip = createLargePasteChip(pastedText);
      if (sideChatDraft) {
        setSidePastes((prev) => [...prev, chip]);
      } else {
        persisted.addLargePaste(chip);
      }
    },
    [sideChatDraft, persisted.addLargePaste],
  );

  const removeLargePaste = useCallback(
    (chipId: string) => {
      if (sideChatDraft) {
        setSidePastes((prev) => prev.filter((item) => item.id !== chipId));
      } else {
        persisted.removeLargePaste(chipId);
      }
    },
    [sideChatDraft, persisted.removeLargePaste],
  );

  const expandLargePaste = useCallback(
    (chipId: string) => {
      if (sideChatDraft) {
        const chip = pastesRef.current.find((item) => item.id === chipId);
        if (!chip) return;
        const current = draftRef.current;
        const nextText =
          current.length === 0
            ? chip.text
            : current.endsWith("\n")
              ? `${current}${chip.text}`
              : `${current}\n\n${chip.text}`;
        sideChatDraft.setDraft(nextText);
        setSidePastes((prev) => prev.filter((item) => item.id !== chipId));
        return;
      }
      persisted.expandLargePaste(chipId);
    },
    [sideChatDraft, persisted.expandLargePaste],
  );

  const buildSubmitPayload = useCallback((textOverride?: string) => {
    const base = textOverride ?? draftRef.current;
    return expandComposerPayload(base, pastesRef.current);
  }, []);

  const snapshotForSend = useCallback(
    () => ({
      text: draftRef.current,
      largePastes: pastesRef.current,
    }),
    [],
  );

  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const restoreAfterFailedSend = useCallback(
    (snapshot: { readonly text: string; readonly largePastes: ReadonlyArray<LargePasteChip> }) => {
      if (sideChatDraft) {
        if (!mountedRef.current) return;
        // Only restore if the draft was cleared while sending; never clobber in-flight user edits.
        if (draftRef.current.trim().length === 0 && snapshot.text.length > 0) {
          sideChatDraft.setDraft(snapshot.text);
        }
        if (pastesRef.current.length === 0 && snapshot.largePastes.length > 0) {
          setSidePastes(snapshot.largePastes);
        }
        return;
      }
      if (draftKey === null) return;
      const latest = getComposerDraft(draftKey);
      // Never clobber in-flight user edits; restore only fields that are currently empty.
      const nextText = latest.text.trim().length === 0 ? snapshot.text : latest.text;
      const nextPastes =
        latest.largePastes.length === 0 && snapshot.largePastes.length > 0
          ? snapshot.largePastes
          : latest.largePastes;
      if (nextText !== latest.text || nextPastes !== latest.largePastes) {
        setComposerDraft(draftKey, { text: nextText, largePastes: nextPastes });
      }
    },
    [sideChatDraft, draftKey],
  );

  const clearAfterSend = useCallback(
    (sentText: string, sentPastes: ReadonlyArray<LargePasteChip> = []) => {
      historyCursorRef.current = null;
      const sentIds = new Set(sentPastes.map((p) => p.id));
      if (sideChatDraft) {
        sideChatDraft.setDraft((current) => (current.trim() === sentText.trim() ? "" : current));
        if (mountedRef.current) {
          setSidePastes((prev) => prev.filter((p) => !sentIds.has(p.id)));
        }
        return;
      }
      // Clear persisted draft directly in store even if the component unmounted while send was in flight.
      if (draftKey === null) return;
      const latest = getComposerDraft(draftKey);
      const remainingPastes = latest.largePastes.filter((p) => !sentIds.has(p.id));
      const nextText = latest.text.trim() === sentText.trim() ? "" : latest.text;
      setComposerDraft(draftKey, { text: nextText, largePastes: remainingPastes });
    },
    [sideChatDraft, draftKey],
  );

  const recordSent = useCallback(
    (prompt: string) => {
      recordSentPrompt(historyScopeKey, prompt);
    },
    [historyScopeKey],
  );

  const navigateHistory = useCallback(
    (direction: "backward" | "forward"): boolean => {
      if (suspended) return false;
      const recorded = getRecordedPrompts(historyScopeKey);
      const entries = mergePromptHistoryEntries(timelineRef.current, recorded);
      const step = stepPromptHistory({
        direction,
        entries,
        cursor: historyCursorRef.current,
        currentText: draftRef.current,
        currentLargePastes: pastesRef.current,
      });
      if (!step) return false;
      historyCursorRef.current = step.cursor;
      setDraftWithPastes(step.text, step.largePastes);
      requestAnimationFrame(() => {
        editorRef.current?.focusAtEnd();
      });
      return true;
    },
    [suspended, historyScopeKey, setDraftWithPastes, editorRef],
  );

  // Prompt Stash
  const stashEntries = usePromptStashStore((state) => state.entries);
  const stashPromptAction = usePromptStashStore((state) => state.stashPrompt);
  const swapStashAction = usePromptStashStore((state) => state.swapEntry);
  const deleteStashAction = usePromptStashStore((state) => state.deleteEntry);
  const [stashMenuOpen, setStashMenuOpen] = useState(false);

  const macPlatform = typeof navigator !== "undefined" ? isMacPlatform(navigator.platform) : false;
  const stashShortcutLabel = macPlatform ? "⌘S" : "Ctrl+S";

  const stashCurrentDraft = useCallback((): boolean => {
    if (suspended) return false;
    const text = draftRef.current;
    const pastes = pastesRef.current;
    if (text.trim().length === 0 && pastes.length === 0) {
      if (stashEntries.length > 0) {
        setStashMenuOpen((open) => !open);
        return true;
      }
      return false;
    }
    const result = stashPromptAction({ prompt: text, largePastes: pastes });
    if (!result.written) return false;
    historyCursorRef.current = null;
    setDraftWithPastes("", []);
    return true;
  }, [suspended, stashEntries.length, stashPromptAction, setDraftWithPastes]);

  const restoreStashEntry = useCallback(
    (entry: PromptStashEntry) => {
      const currentText = draftRef.current;
      const currentPastes = pastesRef.current;
      const hasCurrentDraft = currentText.trim().length > 0 || currentPastes.length > 0;
      // Atomically swap in storage before modifying the composer so QuotaExceededError never loses the active draft.
      const result = swapStashAction(
        entry.id,
        hasCurrentDraft ? { prompt: currentText, largePastes: currentPastes } : null,
      );
      if (!result.written || !result.entry) return;
      historyCursorRef.current = null;
      setDraftWithPastes(result.entry.prompt, result.entry.largePastes);
      setStashMenuOpen(false);
      requestAnimationFrame(() => {
        editorRef.current?.focusAtEnd();
      });
    },
    [swapStashAction, setDraftWithPastes, editorRef],
  );

  const deleteStashEntry = useCallback(
    (entry: PromptStashEntry) => {
      deleteStashAction(entry.id);
    },
    [deleteStashAction],
  );

  // Close stash menu automatically if stash becomes empty.
  useEffect(() => {
    if (stashEntries.length === 0 && stashMenuOpen) {
      setStashMenuOpen(false);
    }
  }, [stashEntries.length, stashMenuOpen]);

  const hasContent = draft.trim().length > 0 || largePastes.length > 0;

  return {
    draft,
    setDraft,
    interactionMode,
    setInteractionMode,
    toggleInteractionMode,
    transferInteractionModeToThread,
    largePastes,
    setLargePastes,
    hasContent,
    handleLargePaste,
    removeLargePaste,
    expandLargePaste,
    buildSubmitPayload,
    snapshotForSend,
    restoreAfterFailedSend,
    clearAfterSend,
    recordSent,
    navigateHistory,
    stashEntries,
    stashMenuOpen,
    setStashMenuOpen,
    stashShortcutLabel,
    stashCurrentDraft,
    restoreStashEntry,
    deleteStashEntry,
  };
}
