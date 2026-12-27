import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { quoteArriving, quoteLeaving } from "../quote/quotedMessage.ts";
import type { ComposerDraftChips } from "./composerDraftChips.ts";
// Unified thread composer state hook combining persistent drafts, large-paste chips,
// ArrowUp/ArrowDown sent prompt history, and Prompt Stash for GOAT 2's ThreadColumn.
import { useEffect, useInsertionEffect, useRef, useState } from "react";
import { useShallow } from "zustand/react/shallow";
import type { ComposerContextRecord, QuotedMessage } from "@goat2/contracts-rs";
import { shortcutLabelForCommand } from "../keybindings";
import { isMacPlatform } from "../lib/utils";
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
  setComposerDraftBotTarget,
  setComposerDraftQuote,
  setComposerDraftChips,
  useComposerDraft,
  type ComposerBotTarget,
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
import { webT } from "../i18n/index.ts";
import { toastManager } from "../components/ui/toast";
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
import { dropVaultedSecretsForDraft } from "./composerSecretStore.ts";
import { noteSentSecrets } from "./composerSecretUi.ts";
import type { ComposerEditorHandle } from "./ComposerPromptEditor.tsx";

export interface ThreadComposerState {
  /** The key of this draft in composerDraftStore. */
  readonly draftKey: string;
  readonly draft: string;
  readonly setDraft: (update: string | ((current: string) => string)) => void;
  readonly largePastes: ReadonlyArray<LargePasteChip>;
  readonly setLargePastes: (next: ReadonlyArray<LargePasteChip>) => void;
  readonly contextRecords: ReadonlyArray<ComposerContextRecord>;
  readonly setContextRecords: (next: ReadonlyArray<ComposerContextRecord>) => void;
  readonly draftChips?: ComposerDraftChips | undefined;
  readonly setDraftChips: (chips: ComposerDraftChips) => void;
  /** The bot this draft goes to instead of the chat's own (bot chats only); null for the chat's own bot. */
  readonly botTarget: ComposerBotTarget | null;
  readonly setBotTarget: (target: ComposerBotTarget | null) => void;
  /** The message this draft replies to. */
  readonly quotedMessage: QuotedMessage | null;
  readonly setQuotedMessage: (quote: QuotedMessage | null) => void;
  readonly hasContent: boolean;
  readonly handleLargePaste: (pastedText: string) => void;
  readonly removeLargePaste: (chipId: string) => void;
  readonly expandLargePaste: (chipId: string) => void;
  /** Swaps a chip for another revision in place (viewer line edit, undo, redo); false when refused (gone or a duplicate). */
  readonly replaceLargePaste: (chipId: string, next: LargePasteChip) => boolean;
  readonly buildSubmitPayload: (
    textOverride?: string,
    uploadedPasteChipIds?: ReadonlySet<string>,
  ) => string;
  readonly snapshotForSend: () => {
    readonly text: string;
    readonly largePastes: ReadonlyArray<LargePasteChip>;
    readonly contextRecords: ReadonlyArray<ComposerContextRecord>;
    readonly botTarget: ComposerBotTarget | null;
    readonly quotedMessage: QuotedMessage | null;
  };
  readonly restoreAfterFailedSend: (snapshot: {
    readonly text: string;
    readonly largePastes: ReadonlyArray<LargePasteChip>;
    readonly contextRecords?: ReadonlyArray<ComposerContextRecord>;
    readonly quotedMessage?: QuotedMessage | null;
  }) => void;
  /** Takes the sent quote off the draft too; a quote picked while the send ran stays. */
  readonly clearAfterSend: (sentText: string, sentPastes?: ReadonlyArray<LargePasteChip>, sentQuote?: QuotedMessage | null) => void;
  /** keepInHistory false: a message to another bot, which ArrowUp must not offer as one to this chat's. */
  readonly recordSent: (prompt: string, createdThreadKey?: string, keepInHistory?: boolean) => void;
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
  /** The threadKey of the chat, when draftKey is not it. */
  readonly chatKey?: string | null;
  /** Optional timeline user prompts (oldest -> newest) merged with recorded sent history. */
  readonly timelinePrompts?: ReadonlyArray<string>;
  readonly editorRef: { readonly current: ComposerEditorHandle | null };
  /** When true (e.g. editing a queued message or answering a dock question), disable history & stash replacement. */
  readonly suspended?: boolean;
  /** This composer can address another bot (a bot chat on this machine). Elsewhere a stored target is never read. */
  readonly botTargets?: boolean | undefined;
  /** Optional upload hook for main/bot threads: uploads collapsed `.txt` pastes eagerly to the host. */
  readonly onPasteUpload?: ((chip: LargePasteChip) => void) | undefined;
  /** Optional cleanup hook for unsent paste discards (remove, inline unwrap, stash, swap-restore). */
  readonly onReleasePasteUpload?: ((chipId: string) => void) | undefined;
  /**
   * True while this composer's pasted-text uploads can start (main and bot threads with uploads available). A chip with no
   * upload in this page (a draft restored after a reload, a paste made while uploads were unavailable) starts its upload
   * when this turns true, so it goes as an attachment instead of inline.
   */
  readonly pasteUploadsAvailable?: boolean | undefined;
  /**
   * The chips that have an upload staged for this draft (the upload store's entries with a paste chip id), which
   * outlive an unmounted composer and a lost connection. With them the composer keeps both sides matched: a chip with
   * no staged upload starts one (a chip another window wrote into the draft, a failed send's restore), and a staged
   * upload whose chip left the draft is let go (another window sent or removed it), or it would ride along with the
   * next message. Without them each chip is asked once per draft and availability.
   */
  readonly pasteUploadChipIds?: ReadonlyArray<string> | undefined;
  /** True while a send is in flight: its message may already name a staged upload, so none is let go until it settles. */
  readonly pasteUploadsHeld?: boolean | undefined;
}): ThreadComposerState {
  const {
    threadId,
    draftKey: explicitDraftKey,
    timelinePrompts = [],
    editorRef,
    suspended = false,
    botTargets = false,
    onPasteUpload,
    onReleasePasteUpload,
    pasteUploadsAvailable = false,
    pasteUploadChipIds,
    pasteUploadsHeld = false,
  } = input;
  const draftKey = composerDraftKeyForThread(explicitDraftKey ?? threadId);
  const owner = useOptionalHostClient();
  const historyScopeKey = explicitDraftKey ?? threadId;
  const chatKey = input.chatKey ?? historyScopeKey;
  const persisted = useComposerDraft(draftKey);
  const { text: draft, largePastes, contextRecords } = persisted;

  const draftRef = useRef(draft);
  const pastesRef = useRef(largePastes);
  const contextRecordsRef = useRef(contextRecords);
  const suspendedRef = useRef(suspended);
  const timelineRef = useRef(timelinePrompts);
  const onPasteUploadRef = useRef(onPasteUpload);
  const onReleasePasteUploadRef = useRef(onReleasePasteUpload);
  // A send in flight may name a staged upload: a chip removed, put inline, replaced or stashed meanwhile keeps its upload
  // until the send settles, when the reconciliation below lets it go (#5628).
  const deferReleases = pasteUploadsHeld && pasteUploadChipIds !== undefined;
  const deferReleasesRef = useRef(deferReleases);
  // ratchet-allow react-effect-hooks -- useLatestRef's commit-time write for refs the handlers below also write ahead of a render
  useInsertionEffect(() => {
    draftRef.current = draft;
    pastesRef.current = largePastes;
    contextRecordsRef.current = contextRecords;
    suspendedRef.current = suspended;
    timelineRef.current = timelinePrompts;
    onPasteUploadRef.current = onPasteUpload;
    onReleasePasteUploadRef.current = onReleasePasteUpload;
    deferReleasesRef.current = deferReleases;
  });
  const releasePasteUpload = (chipId: string) => {
    if (!deferReleasesRef.current) onReleasePasteUploadRef.current?.(chipId);
  };
  // Locals for the persisted draft's functions, so React Compiler keys the callbacks below on the same values as
  // their dependency lists (it cannot preserve memoization keyed on member expressions).
  const {
    text: persistedText,
    setText: setPersistedText,
    setDraft: setPersistedDraft,
    addLargePaste: addPersistedLargePaste,
    removeLargePaste: removePersistedLargePaste,
    replaceLargePaste: replacePersistedLargePaste,
    expandLargePaste: expandPersistedLargePaste,
  } = persisted;

  const botTarget = botTargets ? persisted.botTarget : null;
  const setBotTarget = (target: ComposerBotTarget | null) => {
    if (botTargets || target === null) setComposerDraftBotTarget(draftKey, target);
  };

  const setQuotedMessage = (quote: QuotedMessage | null) => setComposerDraftQuote(draftKey, quote);

  const setDraftChips = (chips: ComposerDraftChips) => setComposerDraftChips(draftKey, chips);

  const setContextRecords = (next: ReadonlyArray<ComposerContextRecord>) => {
    const pruned = pruneStaleTabContextRecords(draftRef.current, next);
    if (areContextRecordsEqual(pruned, contextRecordsRef.current)) return;
    contextRecordsRef.current = pruned;
    setComposerDraftContextRecords(draftKey, pruned);
  };

  const setDraft = (update: string | ((current: string) => string)) => {
    draftRef.current = typeof update === "function" ? update(draftRef.current) : update;
    setPersistedText(update);
  };

  const setLargePastes = (next: ReadonlyArray<LargePasteChip>) => {
    pastesRef.current = next;
    setPersistedDraft({ text: persistedText, largePastes: next });
  };

  /** botTarget absent: the draft keeps the bot it is addressed to, which the target bar shows. */
  const setDraftWithPastes = (nextText: string, nextPastes: ReadonlyArray<LargePasteChip>, nextTarget?: ComposerBotTarget | null) => {
    draftRef.current = nextText;
    pastesRef.current = nextPastes;
    contextRecordsRef.current = [];
    setPersistedDraft({
      text: nextText,
      largePastes: nextPastes,
      contextRecords: [],
      ...(nextTarget !== undefined ? { botTarget: nextTarget } : {}),
    });
  };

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

  const handleLargePaste = (pastedText: string) => {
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
    addPersistedLargePaste(chip);
    onPasteUploadRef.current?.(chip);
  };

  const removeLargePaste = (chipId: string) => {
    releasePasteUpload(chipId);
    removePersistedLargePaste(chipId);
  };

  const expandLargePaste = (chipId: string) => {
    const expanded = expandPersistedLargePaste(chipId);
    if (expanded !== null) {
      releasePasteUpload(chipId);
    }
  };

  const replaceLargePaste = (chipId: string, next: LargePasteChip): boolean => {
    const current = pastesRef.current;
    if (!current.some((item) => item.id === chipId)) return false;
    const duplicate = current.find(
      (item) =>
        item.id !== chipId &&
        (item.id === next.id || (item.contentHash === next.contentHash && item.byteLength === next.byteLength)),
    );
    if (duplicate) {
      toastManager.add({
        type: "info",
        title: webT("composer.pastedTextDuplicate", { name: duplicate.fileName }),
      });
      return false;
    }
    const nextPastes = current.map((item) => (item.id === chipId ? next : item));
    pastesRef.current = nextPastes;
    setHistoryCursor(null);
    // The old revision's upload was never sent: release it, then upload the new revision under its own chip id.
    releasePasteUpload(chipId);
    replacePersistedLargePaste(chipId, next);
    onPasteUploadRef.current?.(next);
    return true;
  };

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
      getComposerDraft(draftKey).contextRecords ?? contextRecordsRef.current;
    const prunedSaved = pruneStaleTabContextRecords(liveText, savedRecords);
    const fallbackRecords = extractContextRecordsFromMarkdown(liveText, prunedSaved);
    const mergedRecords = mergeContextRecords(liveRecords, fallbackRecords);
    return {
      text: liveText,
      largePastes: pastesRef.current,
      contextRecords: mergedRecords,
      // From the store, as the text is: a pick made just before Enter counts.
      botTarget: botTargets ? getComposerDraft(draftKey).botTarget ?? null : null,
      quotedMessage: getComposerDraft(draftKey).quotedMessage ?? null,
    };
  };

  const mountedRef = useRef(true);
  // The draft's chips against the uploads staged for it, as one key that changes only when either set does (an upload's
  // progress never re-runs the effect). null: the caller cannot see its staged uploads.
  const stagedChipKey =
    pasteUploadChipIds === undefined ? null : [...new Set(pasteUploadChipIds)].sort().join("\n");
  const reconcileKey =
    stagedChipKey === null ? null : largePastes.map((chip) => chip.id).join("\n") + "\u0000" + stagedChipKey;
  const ownsPasteUploads = onPasteUpload !== undefined;
  // Mount lifecycle, per draft and while pasted-text uploads can start. It also starts the upload of every chip that has
  // none (upload entries live in memory only): a chip from a draft saved before a reload or restart, one pasted while
  // uploads were unavailable, one another window wrote into this draft or a failed send put back (#5628). With the staged
  // uploads known it also lets go of an upload whose chip left the draft, never while a send is in flight.
  // onPasteUpload is idempotent per chip id, so chips already uploading are kept.
  useEffect(() => {
    mountedRef.current = true;
    if (ownsPasteUploads && stagedChipKey === null) {
      if (pasteUploadsAvailable) {
        for (const chip of pastesRef.current) onPasteUploadRef.current?.(chip);
      }
    } else if (ownsPasteUploads && stagedChipKey !== null) {
      const staged = new Set(stagedChipKey === "" ? [] : stagedChipKey.split("\n"));
      const chips = new Set(pastesRef.current.map((chip) => chip.id));
      if (!pasteUploadsHeld) {
        for (const chipId of staged) if (!chips.has(chipId)) onReleasePasteUploadRef.current?.(chipId);
      }
      if (pasteUploadsAvailable) {
        for (const chip of pastesRef.current) if (!staged.has(chip.id)) onPasteUploadRef.current?.(chip);
      }
    }
    return () => {
      mountedRef.current = false;
    };
  }, [draftKey, pasteUploadsAvailable, ownsPasteUploads, reconcileKey, stagedChipKey, pasteUploadsHeld]);

  const restoreAfterFailedSend = (snapshot: {
    readonly text: string;
    readonly largePastes: ReadonlyArray<LargePasteChip>;
    readonly contextRecords?: ReadonlyArray<ComposerContextRecord>;
    readonly quotedMessage?: QuotedMessage | null;
  }) => {
    const latest = getComposerDraft(draftKey);
    if (snapshot.quotedMessage && !latest.quotedMessage) setComposerDraftQuote(draftKey, snapshot.quotedMessage);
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

  const clearAfterSend = (sentText: string, sentPastes: ReadonlyArray<LargePasteChip> = [], sentQuote: QuotedMessage | null = null) => {
    setHistoryCursor(null);
    const quoted = getComposerDraft(draftKey).quotedMessage;
    if (sentQuote && quoted?.messageId === sentQuote.messageId && quoted?.selectedText === sentQuote.selectedText) setComposerDraftQuote(draftKey, null);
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
    // Clear persisted draft directly in store even if the component unmounted while send was in flight.
    const latest = getComposerDraft(draftKey);
    const remainingPastes = latest.largePastes.filter((p) => !sentIds.has(p.id));
    const nextText = latest.text.trim() === sentText.trim() ? "" : latest.text;
    const nextContextRecords =
      nextText === "" ? [] : pruneStaleTabContextRecords(nextText, latest.contextRecords ?? []);
    setComposerDraft(draftKey, {
      text: nextText,
      largePastes: remainingPastes,
      contextRecords: nextContextRecords,
      ...(nextText === "" ? { botTarget: null } : {}),
    });
    draftRef.current = nextText;
    contextRecordsRef.current = nextContextRecords;
    if (nextText === "") {
      clearLiveEditorIfMatching();
      // Undecided keys stay in memory: the message carried only their names, and the agent may now ask for one.
      dropVaultedSecretsForDraft(historyScopeKey);
    }
  };

  const recordSent = (prompt: string, createdThreadKey?: string, keepInHistory = true) => {
    if (keepInHistory) recordSentPrompt(historyScopeKey, collapseCapabilityContextForDraft(prompt), owner);
    // Only the warning is lost when its code cannot load. The message itself was already sent.
    void noteSentSecrets(createdThreadKey ?? historyScopeKey, prompt).catch(() => undefined);
  };

  const navigateHistory = (direction: "backward" | "forward"): boolean => {
    if (suspended) return false;
    const recorded = getRecordedPrompts(historyScopeKey, owner);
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
  // The stash menu lists every entry, so the composer depends on all of them.
  const stashEntries = usePromptStashStore(useShallow((state) => state.entries));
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

  const stashedQuote = () => (persisted.quotedMessage ? quoteLeaving(chatKey, persisted.quotedMessage) : null);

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
    const result = stashPromptAction({ prompt: text, largePastes: pastes, botTarget, quotedMessage: stashedQuote() });
    if (!result.written) return false;
    for (const paste of pastes) {
      releasePasteUpload(paste.id);
    }
    setHistoryCursor(null);
    setDraftWithPastes("", [], null);
    setQuotedMessage(null);
    return true;
  };

  const restoreStashEntry = (entry: PromptStashEntry) => {
    const currentText = draftRef.current;
    const currentPastes = pastesRef.current;
    const hasCurrentDraft = currentText.trim().length > 0 || currentPastes.length > 0;
    // Atomically swap in storage before modifying the composer so QuotaExceededError never loses the active draft.
    const result = swapStashAction(
      entry.id,
      hasCurrentDraft ? { prompt: currentText, largePastes: currentPastes, botTarget, quotedMessage: stashedQuote() } : null,
    );
    if (!result.written || !result.entry) return;
    for (const paste of currentPastes) {
      releasePasteUpload(paste.id);
    }
    setHistoryCursor(null);
    setDraftWithPastes(result.entry.prompt, result.entry.largePastes, botTargets ? result.entry.botTarget ?? null : null);
    // An empty composer keeps the quote it has, so a stashed text can answer it.
    if (hasCurrentDraft || result.entry.quotedMessage) setQuotedMessage(result.entry.quotedMessage ? quoteArriving(chatKey, result.entry.quotedMessage) : null);
    for (const restoredPaste of result.entry.largePastes) {
      onPasteUploadRef.current?.(restoredPaste);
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
    draftKey,
    draft,
    setDraft,
    largePastes,
    setLargePastes,
    contextRecords,
    setContextRecords,
    draftChips: persisted.draftChips,
    setDraftChips,
    botTarget,
    setBotTarget,
    quotedMessage: persisted.quotedMessage,
    setQuotedMessage,
    hasContent,
    handleLargePaste,
    removeLargePaste,
    expandLargePaste,
    replaceLargePaste,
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

/** The stash menu closes in the render that opens the trigger menu, so the two never show together. */
export function useStashMenuYieldsTo(triggerMenuOpen: boolean, setStashMenuOpen: (open: boolean) => void): void {
  const [wasOpen, setWasOpen] = useState(triggerMenuOpen);
  if (wasOpen === triggerMenuOpen) return;
  setWasOpen(triggerMenuOpen);
  if (triggerMenuOpen) setStashMenuOpen(false);
}
