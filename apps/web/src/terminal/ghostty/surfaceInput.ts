import { isTerminalCopyShortcut, isTerminalPasteShortcut } from "./surfaceShortcuts";
import { resolveEventKeys } from "@goat2/client/runtime/shared/keybindings";
import { isMacPlatform } from "../../lib/utils";
import { withTerminalInputOrder } from "../../state/terminalInputOrder";
import type { GhosttyTerminalCore, GhosttyScrollbar, GhosttyTheme } from "./core";
import type { GhosttyCellMetrics } from "./renderer";
import type { GhosttyTerminalSurfaceOptions } from "./surface";
import {
  classifyTerminalPaste,
  sanitizeTerminalPaste,
  type PasteHazardReport,
  type TerminalPredictiveEcho,
} from "@goat2/client";
import { hangulControl } from "./hangulKeys";

const PASTE_CHUNK_BYTES = 128 * 1024;
const pasteChunkEncoder = new TextEncoder();
let pasteChunkBuffer: Uint8Array | null = null;
const PASTE_START_LENGTH = "\x1b[200~".length;
const PASTE_END_LENGTH = "\x1b[201~".length;
/** v1 wrote input synchronously, so a failure surfaced as an uncaught error from the event. */
function reportInputFailure(sent: Promise<void> | void): void {
  void sent?.catch((error: unknown) => reportError(error));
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
  // Only clear the parked copy; other text may be an active CJK composition.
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

function isTerminalCompositionCommitInput(event: Pick<InputEvent, "inputType">): boolean {
  return (
    event.inputType === "" ||
    event.inputType === "insertCompositionText" ||
    event.inputType === "insertFromComposition"
  );
}

export function isTerminalCompositionKey(
  event: Pick<KeyboardEvent, "isComposing" | "key" | "keyCode">,
  composing: boolean,
): boolean {
  return event.isComposing || composing || event.key === "Process" || event.keyCode === 229;
}

function isTerminalAltGraphText(event: Pick<KeyboardEvent, "getModifierState" | "key">): boolean {
  return event.getModifierState("AltGraph") && [...event.key].length === 1;
}

/** Text input, clipboard ordering, IME and echo on the persistent textarea. */
export abstract class SurfaceInput {
  abstract readonly input: HTMLTextAreaElement;
  abstract readonly prediction: HTMLDivElement | null;
  abstract readonly preedit: HTMLDivElement;
  protected abstract readonly core: GhosttyTerminalCore;
  protected abstract readonly options: GhosttyTerminalSurfaceOptions;
  protected abstract readonly predictor: TerminalPredictiveEcho | null;
  protected abstract visible: boolean;
  protected abstract metrics: GhosttyCellMetrics;
  protected abstract fontSize: number;
  protected abstract fontFamily: string;
  protected abstract theme: GhosttyTheme;
  protected abstract requestRender(): void;
  protected abstract restartCursor(): void;
  protected abstract readScrollbarState(): GhosttyScrollbar | null;
  protected abstract refreshHoveredLink(): void;
  protected abstract scrollViewport(delta: number): void;
  abstract hasSelection(): boolean;
  abstract getSelection(): string;
  abstract clearSelection(): void;
  abstract selectAll(): void;

  protected disposed = false;
  protected forceFullRender = true;
  private compositionInputToSuppress: string | null = null;
  private compositionEndToSuppress: string | null = null;
  private compositionSuppressionTimer: number | null = null;
  private composing = false;
  protected focused = false;
  // MUX-3: while the session reconnects the buffer stays readable, but no keystroke is sent or queued (hollow cursor).
  protected inputBlocked = false;
  // App capture can hide keydowns, so only encoded presses qualify for Kitty releases.
  private readonly encodedKeyCodes = new Set<string>();
  private pasteShortcutToken = 0;
  // Chromium can deliver native paste after the clipboard read resolves.
  // Suppress its duplicate only for the current shortcut gesture.
  private pasteShortcutGesture: { code: string; readText: string } | null = null;
  private pendingInput: Promise<void> | null = null;
  private cancelPasteYield: (() => void) | null = null;
  private pasteConfirmToken = 0;
  private copyShortcutToken = 0;
  private clearSelectionAfterCopy = false;
  private primedCopySelection = "";
  private predictionTimer: number | null = null;

  focus(): void {
    if (this.disposed || !this.visible) return;
    this.input.focus({ preventScroll: true });
  }

  /** Claims before reading; later shortcut or native pastes supersede the pending read. */
  async pasteFromClipboard(
    readText: () => Promise<string>,
    isCurrent: () => boolean = () => true,
  ): Promise<void> {
    const token = ++this.pasteShortcutToken;
    const text = await readText();
    if (this.disposed || this.pasteShortcutToken !== token || !isCurrent()) return;
    this.pasteShortcutToken += 1;
    if (text.length === 0) return;
    return this.sendPaste(text, true);
  }

  /** UTF-16 code units from start whose UTF-8 encoding fits one paste chunk, keeping surrogate pairs whole. */
  private static pasteChunkEnd(text: string, start: number): number {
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

  /** Every paste comes through here: a hazardous one waits for the person's answer. */
  private sendPaste(text: string, skipEmpty = false): Promise<void> | void {
    if (this.inputBlocked) return;
    if (this.options.confirmPaste) {
      const report = classifyTerminalPaste(text, this.core.isBracketedPaste());
      if (report.hazardous) return this.confirmAndSendPaste(text, report, skipEmpty);
    }
    return this.sendConfirmedPaste(text, skipEmpty);
  }

  private async confirmAndSendPaste(
    text: string,
    report: PasteHazardReport,
    skipEmpty: boolean,
  ): Promise<void> {
    const token = ++this.pasteConfirmToken;
    let accepted = text;
    for (let asked = report; ;) {
      const choice = await this.options.confirmPaste?.(asked);
      // Another paste took over, or the terminal went away or stopped taking input while the question was open.
      if (this.disposed || this.inputBlocked || token !== this.pasteConfirmToken) return;
      if (choice !== "paste" && choice !== "sanitize") return;
      if (choice === "sanitize") accepted = sanitizeTerminalPaste(accepted);
      // The program can leave bracketed paste meanwhile, and then every line would run: ask again about that.
      const now = classifyTerminalPaste(accepted, this.core.isBracketedPaste());
      if (now.hazards.every((kind) => asked.hazards.includes(kind))) break;
      asked = now;
    }
    return this.sendConfirmedPaste(accepted, skipEmpty);
  }

  private sendConfirmedPaste(text: string, skipEmpty: boolean): Promise<void> | void {
    // A paste can hold Enter and reach a prompt that does not echo: it ends the predicted echo's line of trust.
    this.resetPrediction();
    if (text.length <= PASTE_CHUNK_BYTES && SurfaceInput.pasteChunkEnd(text, 0) === text.length) {
      const encoded = this.core.encodePaste(text);
      if (!skipEmpty || encoded.length > 0)
        return this.orderInput(() => this.options.onData(encoded));
      return;
    }
    // Freeze the mode at acceptance, even if PTY output changes it between chunks.
    const bracketed = this.core.isBracketedPaste();
    return this.queueInput(async () => {
      const chunks: string[] = [];
      for (let start = 0; start < text.length;) {
        // Start in a new task and give the browser another input and paint opportunity
        // between chunks. Message tasks, unlike timers, are not throttled in a hidden tab.
        await this.yieldPasteChunk();
        if (this.disposed) return;

        const end = SurfaceInput.pasteChunkEnd(text, start);
        const encoded = this.core.encodePaste(text.slice(start, end), bracketed);
        // Keep libghostty's byte transformations and the single outer bracket pair.
        chunks.push(
          bracketed
            ? encoded.slice(
                start === 0 ? 0 : PASTE_START_LENGTH,
                end === text.length ? undefined : -PASTE_END_LENGTH,
              )
            : encoded,
        );
        start = end;
      }
      // Hand off one complete paste to the existing transport queue. Disposing
      // during encoding cannot leave the PTY with a partial bracketed paste.
      const encoded = chunks.join("");
      if (!skipEmpty || encoded.length > 0) this.options.onData(encoded);
    });
  }

  private yieldPasteChunk(): Promise<void> {
    return new Promise<void>((resolve) => {
      const channel = new MessageChannel();
      const done = () => {
        channel.port1.onmessage = null;
        channel.port1.close();
        this.cancelPasteYield = null;
        resolve();
      };
      channel.port1.onmessage = done;
      this.cancelPasteYield = done;
      channel.port2.postMessage(null);
    });
  }

  // While a paste is encoding, input waits behind it. A synchronous v1 encode left
  // the same order, and a synchronous failure still reaches the event's caller.
  private readonly orderInput = (send: () => void | Promise<void>): Promise<void> | void =>
    this.pendingInput === null ? send() : this.queueInput(send);

  protected sendInput(data: string): void {
    // Anything but a typed key (a composition commit, a focus, mouse or wheel report) ends the predicted echo's line of
    // trust (Perf-R6c): the next key waits for its own echo again.
    this.resetPrediction();
    this.writeInput(data);
  }

  private writeInput(data: string): void {
    if (this.inputBlocked) return;
    reportInputFailure(this.orderInput(() => this.options.onData(data)));
  }

  /** Typed text and keys: the echo predictor sees them before they leave (Perf-R6c). */
  private sendTyped(data: string): void {
    this.restartCursor();
    if (this.predictor && !this.inputBlocked) {
      this.predictor.noteInput(data, Date.now());
      this.renderPrediction();
    }
    this.writeInput(data);
  }

  protected resetPrediction(): void {
    if (!this.predictor) return;
    this.predictor.reset();
    this.renderPrediction();
  }

  /**
   * Shows the predicted echo over the cursor cell, or hides it. A timer runs only while characters wait for their echo,
   * to drop them when it is overdue.
   */
  protected renderPrediction(): void {
    const predictor = this.predictor;
    const prediction = this.prediction;
    if (!predictor || !prediction) return;
    if (this.predictionTimer !== null) {
      window.clearTimeout(this.predictionTimer);
      this.predictionTimer = null;
    }
    const text = this.composing || this.inputBlocked || this.disposed ? "" : predictor.predicted;
    if (text.length === 0) {
      if (!prediction.hidden) {
        prediction.hidden = true;
        prediction.textContent = "";
      }
    } else {
      prediction.textContent = text;
      prediction.hidden = false;
      this.stylePrediction();
    }
    const deadline = this.disposed ? null : predictor.deadline;
    if (deadline === null) return;
    this.predictionTimer = window.setTimeout(
      () => {
        this.predictionTimer = null;
        predictor.expire(Date.now());
        this.renderPrediction();
      },
      Math.max(0, deadline - Date.now()),
    );
  }

  /** Places the predicted echo on the cursor cell in the terminal's font, dimmed so it reads as not yet confirmed. */
  protected stylePrediction(): void {
    const prediction = this.prediction;
    if (!prediction || prediction.hidden) return;
    const style = prediction.style;
    const { foreground, background } = this.theme;
    style.left = this.input.style.left;
    style.top = this.input.style.top;
    style.font = `${this.fontSize}px ${this.fontFamily}`;
    style.lineHeight = `${this.metrics.height}px`;
    style.color = `rgba(${foreground.r}, ${foreground.g}, ${foreground.b}, 0.6)`;
    style.backgroundColor = `rgb(${background.r}, ${background.g}, ${background.b})`;
  }

  /** MUX-3: blocks keystrokes and pastes (dropped, never queued) and draws the cursor hollow; reading and copying work. */
  setInputBlocked(blocked: boolean): void {
    if (this.inputBlocked === blocked) return;
    this.inputBlocked = blocked;
    if (blocked) this.predictor?.reset();
    this.renderPrediction();
    this.forceFullRender = true;
    this.requestRender();
  }

  /** MUX-3: sends already-encoded input (a chat code block's paste) behind any typed input; false when refused now.
   * requireBracketedPaste: the data relies on DEC mode 2004, so it is dropped if the program turned the mode off before
   * it dispatches (a queue behind a long paste). Blocked input is re-checked at dispatch too (queueInput). */
  sendEncodedInput(data: string, requireBracketedPaste = false): boolean {
    if (this.disposed || this.inputBlocked || data.length === 0) return false;
    if (requireBracketedPaste && !this.core.isBracketedPaste()) return false;
    this.resetPrediction();
    reportInputFailure(
      this.orderInput(() => {
        if (requireBracketedPaste && !this.core.isBracketedPaste()) return;
        return this.options.onData(data);
      }),
    );
    return true;
  }

  /** MUX-3: input is paused (reconnecting or machine offline): every write path checks this. */
  isInputBlocked(): boolean {
    return this.inputBlocked;
  }

  /** MUX-3: the program enabled bracketed paste (DEC mode 2004). */
  isBracketedPaste(): boolean {
    return this.core.isBracketedPaste();
  }

  private queueInput(send: () => void | Promise<void>): Promise<void> {
    const sent = (this.pendingInput ?? Promise.resolve()).then(() => {
      // GOAT 2 (MUX-3): input that waited behind a paste is dropped, never sent, once input was blocked meanwhile.
      if (!this.disposed && !this.inputBlocked) return send();
    });
    const tail = sent.catch(() => {
      /* The sender still receives the failure. */
    });
    this.pendingInput = tail;
    void tail.then(() => {
      if (this.pendingInput === tail) this.pendingInput = null;
    });
    return sent;
  }

  // The terminal selection is the only browser-readable PRIMARY-like buffer.
  protected pasteTerminalSelection(): void {
    const selection = this.getSelection();
    if (selection.length === 0) return;
    void this.pasteFromClipboard(() => Promise.resolve(selection));
  }

  private readonly onKeyDown = (event: KeyboardEvent) => {
    // A consumed repeat still owes the original encoded press a release.
    if (!event.repeat) this.encodedKeyCodes.delete(event.code);
    // The drawer writes some shortcuts itself from beforeKey; they keep their place behind a pending paste.
    if (
      isTerminalAltGraphText(event) ||
      !withTerminalInputOrder(this.orderInput, () => this.options.beforeKey(event))
    ) {
      return;
    }
    // IME candidates belong to the textarea, even if the key also resembles
    // a local shortcut. Safari signals the initial composition with code 229.
    // Some Korean IMEs commit on Return without firing a trailing compositionend,
    // delivering a non-composing Enter keydown while this.composing is still true:
    // flush any uncommitted syllable once and let Enter flow to the key encoder.
    if (
      this.composing &&
      !event.isComposing &&
      event.keyCode !== 229 &&
      (event.key === "Enter" || event.code === "Enter" || event.code === "NumpadEnter")
    ) {
      const committed = (this.input.value || this.preedit.textContent || "").replace(/\r?\n$/, "");
      this.composing = false;
      this.hidePreedit();
      this.input.value = "";
      if (committed.length > 0) {
        this.sendInput(committed);
        this.armCompositionSuppression(committed, true);
      }
    } else if (isTerminalCompositionKey(event, this.composing)) {
      return;
    }
    const mac = isMacPlatform(navigator.platform);
    const primaryModifier = mac ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
    const selectAllShortcut =
      resolveEventKeys(event).has("a") &&
      primaryModifier &&
      !event.altKey &&
      (mac ? !event.shiftKey : event.shiftKey);
    if (selectAllShortcut) {
      event.preventDefault();
      event.stopPropagation();
      this.selectAll();
      return;
    }
    const pageHistory =
      event.shiftKey &&
      !event.altKey &&
      !event.ctrlKey &&
      !event.metaKey &&
      (event.key === "PageUp" || event.key === "PageDown");
    const jumpHistory =
      event.shiftKey &&
      !event.altKey &&
      primaryModifier &&
      (event.key === "Home" || event.key === "End");
    if ((pageHistory || jumpHistory) && !this.core.isAlternateScreen()) {
      const state = this.readScrollbarState();
      if (state !== null) {
        event.preventDefault();
        event.stopPropagation();
        const delta =
          event.key === "Home"
            ? -state.offset
            : event.key === "End"
              ? state.total - state.len - state.offset
              : Math.max(1, state.len) * (event.key === "PageUp" ? -1 : 1);
        this.scrollViewport(delta);
        return;
      }
    }
    if (isTerminalCopyShortcut(event) && this.hasSelection()) {
      // WebKit can omit copy without DOM selection. Ctrl+Shift+C and Ctrl+Insert need synthesized copy events.
      const selection = this.getSelection();
      this.primeCopy(selection);
      if (event.shiftKey || event.key.toLowerCase() === "insert") {
        event.preventDefault();
        document.execCommand("copy");
      } else {
        // Clear after plain non-mac Ctrl+C so the next press sends SIGINT.
        this.clearSelectionAfterCopy = !event.shiftKey && !isMacPlatform(navigator.platform);
        const clipboard = navigator.clipboard;
        if (typeof clipboard?.writeText === "function") {
          // Defer fallback writes until native copy can claim the token; browsers may omit copy events.
          const token = ++this.copyShortcutToken;
          void Promise.resolve().then(() => {
            if (this.disposed || this.copyShortcutToken !== token) return;
            void clipboard.writeText(selection).then(
              () => {
                if (this.disposed || this.copyShortcutToken !== token) return;
                if (this.clearSelectionAfterCopy) {
                  this.clearSelectionAfterCopy = false;
                  this.clearSelection();
                }
              },
              () => {
                if (this.copyShortcutToken === token) {
                  this.clearSelectionAfterCopy = false;
                }
              },
            );
          });
        }
      }
      return;
    }
    const copyChord =
      primaryModifier &&
      !event.altKey &&
      (mac ? !event.shiftKey : event.shiftKey || event.key.toLowerCase() === "insert");
    if (copyChord && isTerminalCopyShortcut(event)) {
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    if (isTerminalPasteShortcut(event)) {
      const gesture = { code: event.code, readText: "" };
      this.pasteShortcutGesture = gesture;
      const clipboard = navigator.clipboard;
      if (typeof clipboard?.readText === "function") {
        // Keep native paste available if the read is denied. The token drops
        // a late read; the gesture drops a native duplicate when the read wins.
        const token = ++this.pasteShortcutToken;
        void clipboard.readText().then(
          (text) => {
            if (this.disposed || this.pasteShortcutToken !== token) return;
            this.pasteShortcutToken += 1;
            if (text.length === 0) return;
            if (this.pasteShortcutGesture === gesture) gesture.readText = text;
            return this.sendPaste(text);
          },
          () => {},
        );
      }
      return;
    }
    this.clearPrimedCopy();
    // Android IMEs can report the first letter before composition starts, then
    // insert it again. Let the textarea deliver it via input or compositionend.
    if (
      !event.ctrlKey &&
      !event.altKey &&
      !event.metaKey &&
      !event.shiftKey &&
      /^[a-z]$/.test(event.key) &&
      /Android/i.test(navigator.userAgent)
    ) {
      return;
    }
    const control = hangulControl(event);
    if (control !== null) {
      event.preventDefault();
      event.stopPropagation();
      this.sendTyped(control);
      return;
    }
    const data = this.core.encodeKey(event);
    if (data.length === 0) return;
    this.encodedKeyCodes.add(event.code);
    event.preventDefault();
    event.stopPropagation();
    this.sendTyped(data);
  };

  private readonly onKeyUp = (event: KeyboardEvent) => {
    // macOS can omit V keyup while Command is held.
    if (
      event.code === this.pasteShortcutGesture?.code ||
      event.key === "Meta" ||
      event.key === "Control" ||
      event.key === "Shift"
    ) {
      this.pasteShortcutGesture = null;
    }
    if (!this.encodedKeyCodes.delete(event.code)) return;
    if (isTerminalCompositionKey(event, this.composing)) {
      return;
    }
    // Ghostty emits release codes only for Kitty report-event-types sessions.
    if (!this.core.isKittyReleaseReporting()) return;
    const data = this.core.encodeKey(event, "release");
    if (data.length === 0) return;
    event.preventDefault();
    event.stopPropagation();
    this.sendInput(data);
  };

  // A release elsewhere must not leave a press for a later app shortcut to inherit.
  private readonly onWindowKeyUp = (event: KeyboardEvent) => {
    if (event.composedPath().includes(this.input)) return;
    this.encodedKeyCodes.delete(event.code);
  };

  // A fresh press proves a release was missed; repeats can span a focus round trip.
  private readonly onWindowKeyDown = (event: KeyboardEvent) => {
    if (!event.repeat) this.encodedKeyCodes.delete(event.code);
  };

  private readonly onFocus = () => {
    this.setFocused(true);
    this.requestRender();
  };

  private readonly onBlur = () => {
    this.setFocused(false);
    this.pasteShortcutGesture = null;
    // An IME may never send compositionend when focus leaves mid-syllable; a composition
    // left open would hold every later key as IME input, so it ends here with its text.
    if (this.composing) {
      this.composing = false;
      this.input.value = "";
    }
    this.hidePreedit();
    this.refreshHoveredLink();
    this.requestRender();
  };

  // DOM focus events can repeat without a change; report only real transitions.
  private setFocused(focused: boolean): void {
    if (this.focused === focused) return;
    this.focused = focused;
    const data = this.core.encodeFocus(focused);
    if (data.length > 0) this.sendInput(data);
  }

  private primeCopy(selection: string): void {
    this.primedCopySelection = selection;
    primeTerminalCopyInput(this.input, selection);
  }

  protected clearPrimedCopy(): void {
    clearPrimedTerminalCopyInput(this.input, this.primedCopySelection);
    this.primedCopySelection = "";
  }

  private readonly onCopyEvent = (event: ClipboardEvent) => {
    const selection = this.hasSelection() ? this.getSelection() : this.input.value;
    // Menu Copy skips keydown; prime the textarea even without clipboardData for the native action.
    this.primeCopy(selection);
    const result = applyTerminalCopyEvent(selection, event.clipboardData);
    if (result.preventDefault) event.preventDefault();
    if (result.claimWriteFallback) {
      // Native copy wrote successfully; invalidate writeText so it cannot overwrite a later copy.
      this.copyShortcutToken += 1;
      if (this.clearSelectionAfterCopy) {
        this.clearSelectionAfterCopy = false;
        this.clearSelection();
      }
    }
  };

  private readonly onPaste = (event: ClipboardEvent) => {
    // Default textarea insertion would bypass bracketed-paste encoding through onInput.
    event.preventDefault();
    const data = event.clipboardData?.getData("text/plain") ?? "";
    if (data.length === 0) return;
    if (data === this.pasteShortcutGesture?.readText) {
      // The shortcut's clipboard read already sent this paste.
      this.pasteShortcutGesture = null;
      return;
    }
    // The native paste won the race with actual text; a pending clipboard read
    // must not double. An empty native paste leaves the read as the only path.
    this.pasteShortcutToken += 1;
    reportInputFailure(this.sendPaste(data));
  };

  private readonly onCompositionStart = () => {
    this.clearPrimedCopy();
    this.clearCompositionInputSuppression();
    this.composing = true;
    // An IME composition owns the cursor cell: no predicted echo while it composes, and none carried past it.
    this.resetPrediction();
  };

  private readonly onCompositionUpdate = (event: CompositionEvent) => {
    const text = event.data ?? "";
    if (text.length === 0) {
      this.hidePreedit();
      return;
    }
    this.preedit.textContent = text;
    this.stylePreedit();
    this.preedit.hidden = this.paintPreedit();
  };

  private readonly onCompositionEnd = (event: CompositionEvent) => {
    this.composing = false;
    this.hidePreedit();
    const data = this.input.value || event.data || "";
    this.input.value = "";
    if (data.length > 0 && data === this.compositionEndToSuppress) {
      this.compositionEndToSuppress = null;
      return;
    }
    // A commit is never predicted, even an ASCII one: sendInput ends the line of trust.
    if (data.length > 0) this.sendInput(data);
    this.armCompositionSuppression(data, false);
  };

  private readonly onInput = (event: Event) => {
    const inputEvent = event as InputEvent;
    if (inputEvent.isComposing) return;
    if (this.composing) {
      // Korean IMEs can deliver insertLineBreak / insertFromComposition with isComposing=false
      // without a preceding compositionend. Flush pending text (+ CR for line break) once and
      // suppress any late duplicate compositionend/input carrying the same syllable.
      const raw = this.input.value || inputEvent.data || this.preedit.textContent || "";
      const isLineBreak =
        inputEvent.inputType === "insertLineBreak" ||
        (inputEvent.inputType === "insertText" && /[\r\n]/.test(raw));
      if (!isLineBreak && inputEvent.inputType !== "insertFromComposition") return;
      this.composing = false;
      this.hidePreedit();
      this.input.value = "";
      const stripped = raw.replace(/\r?\n$/, "");
      if (stripped.length > 0) {
        this.sendInput(stripped);
        this.armCompositionSuppression(stripped, true);
      }
      if (isLineBreak) this.sendInput("\r");
      return;
    }
    const data = this.input.value || inputEvent.data || "";
    if (data === this.compositionInputToSuppress && isTerminalCompositionCommitInput(inputEvent)) {
      this.clearCompositionInputSuppression();
      this.input.value = "";
      return;
    }
    this.clearCompositionInputSuppression();
    if (data.length > 0) this.sendTyped(data);
    this.input.value = "";
  };

  private armCompositionSuppression(data: string, suppressLateCompositionEnd: boolean): void {
    this.clearCompositionInputSuppression();
    if (data.length === 0) return;
    this.compositionInputToSuppress = data;
    if (suppressLateCompositionEnd) this.compositionEndToSuppress = data;
    this.compositionSuppressionTimer = window.setTimeout(() => {
      this.compositionInputToSuppress = null;
      this.compositionEndToSuppress = null;
      this.compositionSuppressionTimer = null;
    }, 100);
  }

  private clearCompositionInputSuppression(): void {
    if (this.compositionSuppressionTimer !== null) {
      window.clearTimeout(this.compositionSuppressionTimer);
      this.compositionSuppressionTimer = null;
    }
    this.compositionInputToSuppress = null;
    this.compositionEndToSuppress = null;
  }

  /** Draws the composition, or the row without it, into the grid. False when the grid cannot show it now. */
  protected abstract paintPreedit(): boolean;

  private hidePreedit(): void {
    if (this.preedit.hidden && !this.preedit.textContent) return;
    this.preedit.hidden = true;
    this.preedit.textContent = "";
    this.paintPreedit();
  }

  /** Places the composition on the cursor cell, in the terminal's font and colors. */
  protected stylePreedit(): void {
    if (this.preedit.hidden && !this.preedit.textContent) return;
    const style = this.preedit.style;
    const { foreground, background } = this.theme;
    style.left = this.input.style.left;
    style.top = this.input.style.top;
    style.font = `${this.fontSize}px ${this.fontFamily}`;
    style.lineHeight = `${this.metrics.height}px`;
    style.color = `rgb(${foreground.r}, ${foreground.g}, ${foreground.b})`;
    style.backgroundColor = `rgb(${background.r}, ${background.g}, ${background.b})`;
  }

  protected installInputEvents(): void {
    this.input.addEventListener("keydown", this.onKeyDown);
    this.input.addEventListener("keyup", this.onKeyUp);
    // App shortcuts stop propagation at window, so observe the same capture target.
    window.addEventListener("keyup", this.onWindowKeyUp, { capture: true });
    window.addEventListener("keydown", this.onWindowKeyDown, { capture: true });
    this.input.addEventListener("focus", this.onFocus);
    this.input.addEventListener("blur", this.onBlur);
    this.input.addEventListener("input", this.onInput);
    this.input.addEventListener("paste", this.onPaste);
    this.input.addEventListener("copy", this.onCopyEvent);
    this.input.addEventListener("compositionstart", this.onCompositionStart);
    this.input.addEventListener("compositionupdate", this.onCompositionUpdate);
    this.input.addEventListener("compositionend", this.onCompositionEnd);
  }

  protected removeInputEvents(): void {
    this.input.removeEventListener("keydown", this.onKeyDown);
    this.input.removeEventListener("keyup", this.onKeyUp);
    window.removeEventListener("keyup", this.onWindowKeyUp, { capture: true });
    window.removeEventListener("keydown", this.onWindowKeyDown, { capture: true });
    this.input.removeEventListener("focus", this.onFocus);
    this.input.removeEventListener("blur", this.onBlur);
    this.input.removeEventListener("input", this.onInput);
    this.input.removeEventListener("paste", this.onPaste);
    this.input.removeEventListener("copy", this.onCopyEvent);
    this.input.removeEventListener("compositionstart", this.onCompositionStart);
    this.input.removeEventListener("compositionupdate", this.onCompositionUpdate);
    this.input.removeEventListener("compositionend", this.onCompositionEnd);
    this.cancelPasteYield?.();
    if (this.compositionSuppressionTimer !== null) {
      window.clearTimeout(this.compositionSuppressionTimer);
    }
    if (this.predictionTimer !== null) window.clearTimeout(this.predictionTimer);
    this.predictionTimer = null;
    this.prediction?.remove();
  }
}
