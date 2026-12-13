// Hidden IME & clipboard capture sink for the live browser views (RemoteBrowserLiveView, PreviewSessionPicture),
// matching DeviceStreamView's Korean/CJK compositionend + Cmd/Ctrl+V paste pattern so OS IMEs activate reliably in
// Chromium, Electron, and Safari. The parent owns the LiveImeGuard so its take/release control paths can reset it.
import type { LiveViewInputEvent } from "@goat2/contracts-rs";
import { useState, type KeyboardEvent as ReactKeyboardEvent, type RefObject } from "react";

import {
  beginLiveImeComposition,
  buildLiveKeyInputEvent,
  endLiveImeComposition,
  ignoreLiveImeInput,
  resetLiveImeGuard,
  sanitizeLiveInputText,
  suppressLiveImeKey,
  type LiveImeGuard,
} from "./remoteBrowserInput";

interface RemoteBrowserImeSinkProps {
  readonly inputRef: RefObject<HTMLTextAreaElement | null>;
  readonly imeGuard: LiveImeGuard;
  readonly inControl: boolean;
  readonly ariaLabel: string;
  readonly onInput: (event: LiveViewInputEvent) => void;
  /**
   * "send": the sink turns keys into live key input itself. "bubble": keys go on to the container's own key handler,
   * which applies `suppressLiveImeKey` with the same guard (PreviewSessionPicture: browser reload chords, desktop keys).
   */
  readonly keys?: "send" | "bubble";
}

export function RemoteBrowserImeSink({
  inputRef,
  imeGuard,
  inControl,
  ariaLabel,
  onInput,
  keys = "send",
}: RemoteBrowserImeSinkProps) {
  // One ref callback for the sink's lifetime (inputRef and imeGuard keep their identity), so React runs its cleanup
  // only on unmount: a sink that goes away mid-composition leaves no composition behind.
  const [attachSink] = useState(() => (node: HTMLTextAreaElement | null) => {
    inputRef.current = node;
    if (!node) return undefined;
    return () => {
      resetLiveImeGuard(imeGuard);
      if (inputRef.current === node) inputRef.current = null;
    };
  });
  const sendKey = (action: "down" | "up", ev: ReactKeyboardEvent<HTMLTextAreaElement>) => {
    if (!inControl) {
      resetLiveImeGuard(imeGuard);
      return;
    }
    if (suppressLiveImeKey(imeGuard, action, ev, ev.timeStamp)) return;
    if (action === "down" && (ev.metaKey || ev.ctrlKey) && ev.key.toLowerCase() === "v") return;
    const input = buildLiveKeyInputEvent(action, ev);
    if (!input) return;
    ev.preventDefault();
    ev.stopPropagation();
    onInput(input);
  };
  return (
    <textarea
      ref={attachSink}
      data-remote-browser-ime=""
      aria-label={ariaLabel}
      tabIndex={-1}
      autoCapitalize="off"
      autoCorrect="off"
      autoComplete="off"
      spellCheck={false}
      className="pointer-events-none absolute top-0 left-0 size-px opacity-0"
      onBlur={() => resetLiveImeGuard(imeGuard)}
      onCompositionStart={() => {
        if (inControl) beginLiveImeComposition(imeGuard);
        else resetLiveImeGuard(imeGuard);
      }}
      onCompositionEnd={(ev) => {
        const target = ev.currentTarget;
        if (!inControl) {
          resetLiveImeGuard(imeGuard);
          target.value = "";
          return;
        }
        const committed = endLiveImeComposition(imeGuard, ev.data, ev.timeStamp, target.value);
        target.value = "";
        if (committed) onInput({ type: "text", text: committed });
      }}
      onInput={(ev) => {
        const target = ev.currentTarget;
        if (!inControl) {
          resetLiveImeGuard(imeGuard);
          target.value = "";
          return;
        }
        const native = ev.nativeEvent as InputEvent;
        if (imeGuard.composing || native.isComposing) return;
        const raw = target.value;
        if (ignoreLiveImeInput(imeGuard, native, sanitizeLiveInputText(raw) ?? "", ev.timeStamp)) {
          target.value = "";
          return;
        }
        const value = sanitizeLiveInputText(raw);
        target.value = "";
        if (value) onInput({ type: "text", text: value });
      }}
      onPaste={(ev) => {
        if (!inControl) return;
        const raw = ev.clipboardData?.getData("text/plain") ?? "";
        ev.currentTarget.value = "";
        const text = sanitizeLiveInputText(raw);
        if (!text) return;
        ev.preventDefault();
        ev.stopPropagation();
        onInput({ type: "text", text });
      }}
      onKeyDown={keys === "send" ? (ev) => sendKey("down", ev) : undefined}
      onKeyUp={keys === "send" ? (ev) => sendKey("up", ev) : undefined}
    />
  );
}
