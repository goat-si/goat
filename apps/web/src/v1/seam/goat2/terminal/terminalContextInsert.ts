// Bridges terminal "Add to chat" selections (ThreadTerminalDrawer) into GOAT 2's published main composer
// (threads/mainComposer.ts), formatting a safe fenced block with the terminal label and line range.
import { useMainComposer, type MainComposerSend } from "../../../../threads/mainComposer.ts";
import { webT } from "../../../../i18n/index.ts";
import { buildTerminalContextChip } from "@goat2/client";
import { queryActiveComposerInput } from "../../composerHandleContext.ts";
import {
  formatTerminalContextLabel,
  normalizeTerminalContextText,
  type TerminalContextSelection,
} from "../../../lib/terminalContext";

function fenceForText(text: string): string {
  let maxRun = 2;
  for (const match of text.matchAll(/`+/g)) {
    if (match[0].length > maxRun) maxRun = match[0].length;
  }
  return "`".repeat(maxRun + 1);
}

function readActiveComposerDraft(): string {
  const input = queryActiveComposerInput();
  if (!input) return "";
  if (input instanceof HTMLTextAreaElement) return input.value;
  return input.textContent ?? "";
}

/** Formats a terminal selection as a fenced Markdown snippet ready to append to the active composer draft. */
export function formatTerminalContextInsert(
  selection: TerminalContextSelection,
  existingDraft = "",
): string {
  // MUX-3: ANSI-free and capped at 8 KiB / 200 lines, keeping the head and the tail around one omission line.
  const normalized = buildTerminalContextChip(normalizeTerminalContextText(selection.text), {
    source: { label: "", machineName: "", cwd: null },
    targetMachineName: "",
    omissionLine: (count) => webT("mux.terminal.omitted", { count }),
  }).text;
  if (normalized.length === 0) return "";
  const label = formatTerminalContextLabel(selection);
  const fence = fenceForText(normalized);
  const block = `Terminal context (${label}):\n${fence}\n${normalized}\n${fence}\n`;
  if (existingDraft.trim().length === 0) return block;
  if (existingDraft.endsWith("\n\n")) return block;
  if (existingDraft.endsWith("\n")) return `\n${block}`;
  return `\n\n${block}`;
}

/** Inserts a terminal selection into a published MainComposerSend; returns true when inserted. */
export function insertTerminalContextIntoComposer(
  composer: MainComposerSend | null,
  selection: TerminalContextSelection,
  existingDraft?: string,
): boolean {
  if (!composer) return false;
  const formatted = formatTerminalContextInsert(selection, existingDraft ?? readActiveComposerDraft());
  if (!formatted) return false;
  composer.insert(formatted);
  return true;
}

export const TERMINAL_ATTACH_SELECTION_LABEL = "Attach selection as context";

export type TerminalAttachSelectionAction = {
  readonly label: typeof TERMINAL_ATTACH_SELECTION_LABEL;
  readonly ariaLabel: string;
  readonly disabled: boolean;
  readonly selection: TerminalContextSelection | null;
  readonly attach: () => boolean;
};

/** Builds a disabled-aware "Attach selection as context" action bound to a composer and terminal selection. */
export function createTerminalAttachSelectionAction(
  composer: MainComposerSend | null,
  selection: TerminalContextSelection | null,
  existingDraft?: string,
): TerminalAttachSelectionAction {
  const hasUsableSelection =
    selection !== null && normalizeTerminalContextText(selection.text).length > 0;
  const disabled = composer === null || !hasUsableSelection;
  const ariaLabel = hasUsableSelection
    ? `${TERMINAL_ATTACH_SELECTION_LABEL} (${formatTerminalContextLabel(selection)})`
    : TERMINAL_ATTACH_SELECTION_LABEL;
  return {
    label: TERMINAL_ATTACH_SELECTION_LABEL,
    ariaLabel,
    disabled,
    selection,
    attach: () =>
      disabled || selection === null
        ? false
        : insertTerminalContextIntoComposer(composer, selection, existingDraft),
  };
}

/** Returns an "Attach selection as context" action bound to the thread's published main composer. */
export function useTerminalAttachSelection(
  threadId: string | null,
  selection: TerminalContextSelection | null,
): TerminalAttachSelectionAction {
  const mainComposer = useMainComposer(threadId);
  return createTerminalAttachSelectionAction(mainComposer, selection);
}

/** Returns an `onAddTerminalContext` callback bound to the thread's published main composer. */
export function useTerminalContextInserter(
  threadId: string | null,
): (selection: TerminalContextSelection) => void {
  const mainComposer = useMainComposer(threadId);
  return (selection: TerminalContextSelection) => {
      insertTerminalContextIntoComposer(mainComposer, selection);
    };
}
