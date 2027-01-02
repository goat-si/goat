import { resolveEventKeys } from "@goat2/client/runtime/shared/keybindings";
import { isMacPlatform } from "../../lib/utils";

export function isTerminalCopyShortcut(
  event: Pick<KeyboardEvent, "altKey" | "code" | "ctrlKey" | "key" | "metaKey" | "shiftKey">,
  platform = navigator.platform,
) {
  const keys = resolveEventKeys(event);
  if (keys.has("insert") && !isMacPlatform(platform)) {
    return event.ctrlKey && !event.shiftKey && !event.metaKey;
  }
  if (!keys.has("c")) return false;
  return isMacPlatform(platform) ? event.metaKey : event.ctrlKey;
}

export function isTerminalPasteShortcut(
  event: Pick<KeyboardEvent, "altKey" | "code" | "ctrlKey" | "key" | "metaKey" | "shiftKey">,
  platform = navigator.platform,
) {
  const keys = resolveEventKeys(event);
  if (keys.has("insert") && !isMacPlatform(platform)) {
    return event.shiftKey && !event.ctrlKey && !event.metaKey;
  }
  if (!keys.has("v")) return false;
  return isMacPlatform(platform) ? event.metaKey : event.ctrlKey && event.shiftKey;
}

/** Primes native and Electron menu copy from the focused textarea; canvas has no DOM selection. */
export function primeTerminalCopyInput(
  input: Pick<HTMLTextAreaElement, "value" | "select">,
  selection: string,
): void {
  input.value = selection;
  if (selection.length === 0) return;
  input.select();
}

export function clearPrimedTerminalCopyInput(
  input: Pick<HTMLTextAreaElement, "value">,
  primedSelection: string,
): void {
  if (primedSelection.length === 0 || input.value !== primedSelection) return;
  input.value = "";
}

export function applyTerminalCopyEvent(
  selection: string,
  clipboardData: { setData: (type: string, data: string) => void } | null | undefined,
): { preventDefault: boolean; claimWriteFallback: boolean } {
  if (selection.length === 0 || !clipboardData) {
    return { preventDefault: false, claimWriteFallback: false };
  }
  clipboardData.setData("text/plain", selection);
  return { preventDefault: true, claimWriteFallback: true };
}

export function isTerminalCompositionKey(
  event: Pick<KeyboardEvent, "isComposing" | "key" | "keyCode">,
  composing: boolean,
): boolean {
  return event.isComposing || composing || event.key === "Process" || event.keyCode === 229;
}

export function isTerminalCompositionCommitInput(event: Pick<InputEvent, "inputType">): boolean {
  return (
    event.inputType === "" ||
    event.inputType === "insertCompositionText" ||
    event.inputType === "insertFromComposition"
  );
}

export function isTerminalAltGraphText(event: Pick<KeyboardEvent, "getModifierState" | "key">): boolean {
  return event.getModifierState("AltGraph") && [...event.key].length === 1;
}

export const PASTE_CHUNK_BYTES = 128 * 1024;
const pasteChunkEncoder = new TextEncoder();
let pasteChunkBuffer: Uint8Array | null = null;

/** UTF-16 code units from start whose UTF-8 encoding fits one paste chunk, keeping surrogate pairs whole. */
export function terminalPasteChunkEnd(text: string, start: number): number {
  pasteChunkBuffer ??= new Uint8Array(PASTE_CHUNK_BYTES);
  const { read } = pasteChunkEncoder.encodeInto(
    text.slice(start, start + PASTE_CHUNK_BYTES),
    pasteChunkBuffer,
  );
  let end = start + Math.max(read, 1);
  const last = text.charCodeAt(end - 1);
  if (end < text.length && end - start > 1 && last >= 0xd800 && last <= 0xdbff) end--;
  return end;
}
