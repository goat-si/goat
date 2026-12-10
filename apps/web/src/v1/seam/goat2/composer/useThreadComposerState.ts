import { setSideChatDraftChips, useSideChatDraftChips } from "../sideChat/sideChatDrafts.ts";
import type { ComposerDraftChips } from "./composerDraftChips.ts";
// Unified thread composer state hook combining persistent drafts, large-paste chips,
// ArrowUp/ArrowDown sent prompt history, and Prompt Stash for GOAT 2's ThreadColumn.
import { useCallback, useEffect, useInsertionEffect, useRef, useState } from "react";
import type { ComposerContextRecord } from "@goat2/contracts-rs";
import { shortcutLabelForCommand } from "../../../keybindings";
import { isMacPlatform } from "../../../lib/utils";
import { useResolvedKeybindings } from "../keybindingsStore.ts";
import {
  areContextRecordsEqual,
  extractContextRecordsFromMarkdown,
  mergeContextRecords,
  pruneStaleTabContextRecords,
} from "./composerContextRecords.ts";
import {
  composerDraftKeyForThread,
  getComposerDraft,
  setComposerDraft,
  setComposerDraftContextRecords,
  setComposerDraftChips,
  useComposerDraft,
} from "./composerDraftStore.ts";
import {
  getRecordedPrompts,
  mergePromptHistoryEntries,
  recordSentPrompt,
  stepPromptHistory,
  type PromptHistoryCursor,
} from "./composerPromptHistory.ts";
import {
  collapseCapabilityContextForDraft,
  expandCapabilityChipsForSend,
} from "./composerCapabilityContext.ts";
import { webT } from "../../../../i18n/index.ts";
import { toastManager } from "../../../components/ui/toast";
import {
  createLargePasteChip,
  expandComposerPayload,
  unwrapLargePasteIntoText,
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
  readonly largePastes: ReadonlyArray<LargePasteChip>;
  readonly setLargePastes: (next: ReadonlyArray<LargePasteChip>) => void;
  readonly contextRecords: ReadonlyArray<ComposerContextRecord>;
  readonly setContextRecords: (next: ReadonlyArray<ComposerContextRecord>) => void;
  readonly draftChips?: ComposerDraftChips | undefined;
  readonly setDraftChips: (chips: ComposerDraftChips) => void;
  readonly hasContent: boolean;
  readonly handleLargePaste: (pastedText: string) => void;
  readonly removeLargePaste: (chipId: string) => void;
  readonly expandLargePaste: (chipId: string) => void;
  readonly buildSubmitPayload: (
    textOverride?: string,
    uploadedPasteChipIds?: ReadonlySet<string>,
  ) => string;
  readonly snapshotForSend: () => {
    readonly text: string;
    readonly largePastes: ReadonlyArray<LargePasteChip>;
    readonly contextRecords: ReadonlyArray<ComposerContextRecord>;
  };
  readonly restoreAfterFailedSend: (snapshot: {
    readonly text: string;
    readonly largePastes: ReadonlyArray<LargePasteChip>;
    readonly contextRecords?: ReadonlyArray<ComposerContextRecord>;
  }) => void;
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
  /** Optional upload hook for main/bot threads: uploads collapsed `.txt` pastes eagerly to the host. */
  readonly onPasteUpload?: ((chip: LargePasteChip) => void) | undefined;
  /** Optional cleanup hook for unsent paste discards (remove, inline unwrap, stash, swap-restore). */
  readonly onReleasePasteUpload?: ((chipId: string) => void) | undefined;
}): ThreadComposerState {
  const {
    threadId,
    draftKey: explicitDraftKey,
    sideChatDraft = null,
    timelinePrompts = [],
    editorRef,
    suspended = false,
    onPasteUpload,
    onReleasePasteUpload,
  } = input;
  const draftKey = sideChatDraft ? null : (explicitDraftKey ?? composerDraftKeyForThread(threadId));
  const historyScopeKey = explicitDraftKey ?? threadId;
  const persisted = useComposerDraft(draftKey);
  const sideDraftChips = useSideChatDraftChips(sideChatDraft ? threadId : null);
  const [sidePastes, setSidePastes] = useState<ReadonlyArray<LargePasteChip>>([]);
  const [sideContextRecords, setSideContextRecords] = useState<
    ReadonlyArray<ComposerContextRecord>
  >([]);

  // Clear ephemeral side-chat pastes and context records when switching side chat thread, in the render that sees it.
  const [sideThreadId, setSideThreadId] = useState(threadId);
  if (sideThreadId !== threadId) {
    setSideThreadId(threadId);
    setSidePastes([]);
    setSideContextRecords([]);
  }

  const draft = sideChatDraft ? sideChatDraft.draft : persisted.text;
  const largePastes = sideChatDraft ? sidePastes : persisted.largePastes;
  const contextRecords = sideChatDraft ? sideContextRecords : persisted.contextRecords;

  const draftRef = useRef(draft);
  const pastesRef = useRef(largePastes);
  const contextRecordsRef = useRef(contextRecords);
  const suspendedRef = useRef(suspended);
  const timelineRef = useRef(timelinePrompts);
  const onPasteUploadRef = useRef(onPasteUpload);
  const onReleasePasteUploadRef = useRef(onReleasePasteUpload);
  // ratchet-allow react-effect-hooks -- useLatestRef's commit-time write for refs the handlers below also write ahead of a render
  useInsertionEffect(() => {
    draftRef.current = draft;
    pastesRef.current = largePastes;
    contextRecordsRef.current = contextRecords;
    suspendedRef.current = suspended;
    timelineRef.current = timelinePrompts;
    onPasteUploadRef.current = onPasteUpload;
    onReleasePasteUploadRef.current = onReleasePasteUpload;
  });
  // Locals for the persisted draft's functions, so React Compiler keys the callbacks below on the same values as
  // their dependency lists (it cannot preserve memoization keyed on member expressions).
  const {
    text: persistedText,
    setText: setPersistedText,
    setDraft: setPersistedDraft,
    addLargePaste: addPersistedLargePaste,
    removeLargePaste: removePersistedLargePaste,
    expandLargePaste: expandPersistedLargePaste,
  } = persisted;

  const setDraftChips = (chips: ComposerDraftChips) => { if (sideChatDraft && threadId) setSideChatDraftChips(threadId, draftRef.current, chips); else if (draftKey !== null) setComposerDraftChips(draftKey, chips); };

  const setContextRecords = (next: ReadonlyArray<ComposerContextRecord>) => {
    const pruned = pruneStaleTabContextRecords(draftRef.current, next);
    if (areContextRecordsEqual(pruned, contextRecordsRef.current)) return;
    contextRecordsRef.current = pruned;
    if (sideChatDraft) {
      setSideContextRecords(pruned);
    } else if (draftKey !== null) {
      setComposerDraftContextRecords(draftKey, pruned);
    }
  };

  const setDraft = useCallback(
    (update: string | ((current: string) => string)) => {
      draftRef.current = typeof update === "function" ? update(draftRef.current) : update;
      if (sideChatDraft) {
        sideChatDraft.setDraft(update);
      } else {
        setPersistedText(update);
      }
    },
    [sideChatDraft, setPersistedText],
  );

  const setLargePastes = useCallback(
    (next: ReadonlyArray<LargePasteChip>) => {
      pastesRef.current = next;
      if (sideChatDraft) {
        setSidePastes(next);
      } else {
        setPersistedDraft({ text: persistedText, largePastes: next });
      }
    },
    [sideChatDraft, setPersistedDraft, persistedText],
  );

  const setDraftWithPastes = useCallback(
    (nextText: string, nextPastes: ReadonlyArray<LargePasteChip>) => {
      draftRef.current = nextText;
      pastesRef.current = nextPastes;
      contextRecordsRef.current = [];
      if (sideChatDraft) {
        sideChatDraft.setDraft(nextText);
        setSidePastes(nextPastes);
        setSideContextRecords([]);
      } else {
        setPersistedDraft({ text: nextText, largePastes: nextPastes, contextRecords: [] });
      }
    },
    [sideChatDraft, setPersistedDraft],
  );

  // Prompt history cursor, tagged with the thread/bot scope it browses. Leaving that scope, or editing the text away
  // from the recalled entry, ends history browsing for good: the render that sees it lets the cursor go.
  const [historyCursor, setHistoryCursor] = useState<{ readonly scopeKey: string | null; readonly cursor: PromptHistoryCursor } | null>(null);
  if (
    historyCursor !== null &&
    (historyCursor.scopeKey !== historyScopeKey ||
      historyCursor.cursor.recalledText !== draft ||
      largePastes.length > 0)
  ) {
    setHistoryCursor(null);
  }

  const handleLargePaste = useCallback(
    (pastedText: string) => {
      const existingNames = pastesRef.current.map((item) => item.fileName);
      const chip = createLargePasteChip(pastedText, { existingNames });
      const duplicate = pastesRef.current.find(
        (item) => item.contentHash === chip.contentHash && item.byteLength === chip.byteLength,
      );
      if (duplicate) {
        toastManager.add({
          type: "info",
          title: webT("composer.pastedTextDuplicate", { name: duplicate.fileName }),
        });
        return;
      }
      setHistoryCursor(null);
      if (sideChatDraft) {
        setSidePastes((prev) => [...prev, chip]);
      } else {
        addPersistedLargePaste(chip);
        onPasteUploadRef.current?.(chip);
      }
    },
    [sideChatDraft, addPersistedLargePaste],
  );

  const removeLargePaste = useCallback(
    (chipId: string) => {
      onReleasePasteUploadRef.current?.(chipId);
      if (sideChatDraft) {
        setSidePastes((prev) => prev.filter((item) => item.id !== chipId));
      } else {
        removePersistedLargePaste(chipId);
      }
    },
    [sideChatDraft, removePersistedLargePaste],
  );

  const expandLargePaste = useCallback(
    (chipId: string) => {
      if (sideChatDraft) {
        const chip = pastesRef.current.find((item) => item.id === chipId);
        if (!chip) return;
        const unwrapped = unwrapLargePasteIntoText(draftRef.current, chip);
        if (!unwrapped.ok) return;
        onReleasePasteUploadRef.current?.(chipId);
        sideChatDraft.setDraft(unwrapped.text);
        setSidePastes((prev) => prev.filter((item) => item.id !== chipId));
        return;
      }
      const expanded = expandPersistedLargePaste(chipId);
      if (expanded !== null) {
        onReleasePasteUploadRef.current?.(chipId);
      }
    },
    [sideChatDraft, expandPersistedLargePaste],
  );

  const buildSubmitPayload = (
    textOverride?: string,
    uploadedPasteChipIds?: ReadonlySet<string>,
  ) => {
    const base = textOverride ?? draftRef.current;
    return expandCapabilityChipsForSend(
      expandComposerPayload(base, pastesRef.current, uploadedPasteChipIds),
    );
  };

  const snapshotForSend = () => {
    const liveText =
      !suspendedRef.current && editorRef.current
        ? editorRef.current.getValue()
        : draftRef.current;
    const liveRecords =
      !suspendedRef.current && editorRef.current
        ? editorRef.current.getContextRecords()
        : [];
    const savedRecords =
      !sideChatDraft && draftKey !== null
        ? (getComposerDraft(draftKey).contextRecords ?? contextRecordsRef.current)
        : contextRecordsRef.current;
    const prunedSaved = pruneStaleTabContextRecords(liveText, savedRecords);
    const fallbackRecords = extractContextRecordsFromMarkdown(liveText, prunedSaved);
    const mergedRecords = mergeContextRecords(liveRecords, fallbackRecords);
    return {
      text: liveText,
      largePastes: pastesRef.current,
      contextRecords: mergedRecords,
    };
  };

  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const restoreAfterFailedSend = (snapshot: {
    readonly text: string;
    readonly largePastes: ReadonlyArray<LargePasteChip>;
    readonly contextRecords?: ReadonlyArray<ComposerContextRecord>;
  }) => {
    if (sideChatDraft) {
      if (!mountedRef.current) return;
      // Only restore if the draft was cleared while sending; never clobber in-flight user edits.
      if (draftRef.current.trim().length === 0 && snapshot.text.length > 0) {
        sideChatDraft.setDraft(snapshot.text);
        if (snapshot.contextRecords && snapshot.contextRecords.length > 0) {
          setSideContextRecords(pruneStaleTabContextRecords(snapshot.text, snapshot.contextRecords));
        }
      }
      if (pastesRef.current.length === 0 && snapshot.largePastes.length > 0) {
        setSidePastes(snapshot.largePastes);
      }
      return;
    }
    if (draftKey === null) return;
    const latest = getComposerDraft(draftKey);
    // Never clobber in-flight user edits; restore only fields that are currently empty.
    const restoringText = latest.text.trim().length === 0;
    const nextText = restoringText ? snapshot.text : latest.text;
    const nextPastes =
      latest.largePastes.length === 0 && snapshot.largePastes.length > 0
        ? snapshot.largePastes
        : latest.largePastes;
    const nextContextRecords =
      restoringText && snapshot.contextRecords && snapshot.contextRecords.length > 0
        ? pruneStaleTabContextRecords(nextText, snapshot.contextRecords)
        : (latest.contextRecords ?? []);
    if (
      nextText !== latest.text ||
      nextPastes !== latest.largePastes ||
      !areContextRecordsEqual(nextContextRecords, latest.contextRecords)
    ) {
      setComposerDraft(draftKey, {
        text: nextText,
        largePastes: nextPastes,
        contextRecords: nextContextRecords,
      });
    }
  };

  const clearAfterSend = (sentText: string, sentPastes: ReadonlyArray<LargePasteChip> = []) => {
    setHistoryCursor(null);
    const sentIds = new Set(sentPastes.map((p) => p.id));
    const clearLiveEditorIfMatching = () => {
      if (
        mountedRef.current &&
        !suspendedRef.current &&
        editorRef.current &&
        editorRef.current.getValue().trim() === sentText.trim()
      ) {
        editorRef.current.setValue("");
      }
    };
    if (sideChatDraft) {
      const clearedText = draftRef.current.trim() === sentText.trim();
      sideChatDraft.setDraft((current) => (current.trim() === sentText.trim() ? "" : current));
      if (clearedText) {
        draftRef.current = "";
        contextRecordsRef.current = [];
      }
      if (mountedRef.current) {
        setSidePastes((prev) => prev.filter((p) => !sentIds.has(p.id)));
        if (clearedText) {
          setSideContextRecords([]);
        }
      }
      clearLiveEditorIfMatching();
      return;
    }
    // Clear persisted draft directly in store even if the component unmounted while send was in flight.
    if (draftKey === null) return;
    const latest = getComposerDraft(draftKey);
    const remainingPastes = latest.largePastes.filter((p) => !sentIds.has(p.id));
    const nextText = latest.text.trim() === sentText.trim() ? "" : latest.text;
    const nextContextRecords =
      nextText === "" ? [] : pruneStaleTabContextRecords(nextText, latest.contextRecords ?? []);
    setComposerDraft(draftKey, {
      text: nextText,
      largePastes: remainingPastes,
      contextRecords: nextContextRecords,
    });
    draftRef.current = nextText;
    contextRecordsRef.current = nextContextRecords;
    if (nextText === "") {
      clearLiveEditorIfMatching();
    }
  };

  const recordSent = (prompt: string) => {
    recordSentPrompt(historyScopeKey, collapseCapabilityContextForDraft(prompt));
  };

  const navigateHistory = (direction: "backward" | "forward"): boolean => {
    if (suspended) return false;
    const recorded = getRecordedPrompts(historyScopeKey);
    const entries = mergePromptHistoryEntries(
      timelineRef.current.map(collapseCapabilityContextForDraft),
      recorded,
    );
    const step = stepPromptHistory({
      direction,
      entries,
      cursor: historyCursor?.scopeKey === historyScopeKey ? historyCursor.cursor : null,
      currentText: draftRef.current,
      currentLargePastes: pastesRef.current,
    });
    if (!step) return false;
    setHistoryCursor(step.cursor === null ? null : { scopeKey: historyScopeKey, cursor: step.cursor });
    setDraftWithPastes(step.text, step.largePastes);
    requestAnimationFrame(() => {
      editorRef.current?.focusAtEnd();
    });
    return true;
  };

  // Prompt Stash
  const stashEntries = usePromptStashStore((state) => state.entries);
  const stashPromptAction = usePromptStashStore((state) => state.stashPrompt);
  const swapStashAction = usePromptStashStore((state) => state.swapEntry);
  const deleteStashAction = usePromptStashStore((state) => state.deleteEntry);
  const [stashMenuOpen, setStashMenuOpen] = useState(false);

  const keybindings = useResolvedKeybindings();
  const macPlatform = typeof navigator !== "undefined" ? isMacPlatform(navigator.platform) : false;
  const stashShortcutLabel =
    shortcutLabelForCommand(keybindings, "composer.stash", {
      platform: macPlatform ? "MacIntel" : "Linux",
      context: { terminalFocus: false, editableFocus: true, composerFocus: true },
    }) ?? "";

  const stashCurrentDraft = (): boolean => {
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
    for (const paste of pastes) {
      onReleasePasteUploadRef.current?.(paste.id);
    }
    setHistoryCursor(null);
    setDraftWithPastes("", []);
    return true;
  };

  const restoreStashEntry = (entry: PromptStashEntry) => {
    const currentText = draftRef.current;
    const currentPastes = pastesRef.current;
    const hasCurrentDraft = currentText.trim().length > 0 || currentPastes.length > 0;
    // Atomically swap in storage before modifying the composer so QuotaExceededError never loses the active draft.
    const result = swapStashAction(
      entry.id,
      hasCurrentDraft ? { prompt: currentText, largePastes: currentPastes } : null,
    );
    if (!result.written || !result.entry) return;
    for (const paste of currentPastes) {
      onReleasePasteUploadRef.current?.(paste.id);
    }
    setHistoryCursor(null);
    setDraftWithPastes(result.entry.prompt, result.entry.largePastes);
    if (!sideChatDraft) {
      for (const restoredPaste of result.entry.largePastes) {
        onPasteUploadRef.current?.(restoredPaste);
      }
    }
    setStashMenuOpen(false);
    requestAnimationFrame(() => {
      editorRef.current?.focusAtEnd();
    });
  };

  const deleteStashEntry = (entry: PromptStashEntry) => {
    deleteStashAction(entry.id);
  };

  // Close stash menu automatically if stash becomes empty (settled in the render that sees it empty).
  if (stashEntries.length === 0 && stashMenuOpen) setStashMenuOpen(false);

  const hasContent = draft.trim().length > 0 || largePastes.length > 0;

  return {
    draft,
    setDraft,
    largePastes,
    setLargePastes,
    contextRecords,
    setContextRecords,
    draftChips: sideChatDraft ? sideDraftChips : persisted.draftChips,
    setDraftChips,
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
