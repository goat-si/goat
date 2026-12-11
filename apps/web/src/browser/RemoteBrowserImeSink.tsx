// Hidden IME & clipboard capture sink for RemoteBrowserLiveView (matching DeviceStreamView's
// Korean/CJK compositionend + Cmd/Ctrl+V paste pattern so OS IMEs activate reliably in Chromium,
// Electron, and Safari).
import type { LiveViewInputEvent } from "@goat2/contracts-rs";
import type { RefObject } from "react";

import { buildLiveKeyInputEvent, sanitizeLiveInputText } from "./remoteBrowserInput";

interface RemoteBrowserImeSinkProps {
  readonly inputRef: RefObject<HTMLTextAreaElement | null>;
  readonly composingRef: RefObject<boolean>;
  readonly inControl: boolean;
  readonly ariaLabel: string;
  readonly onInput: (event: LiveViewInputEvent) => void;
}

export function RemoteBrowserImeSink({
  inputRef,
  composingRef,
  inControl,
  ariaLabel,
  onInput,
}: RemoteBrowserImeSinkProps) {
  return (
    <textarea
      ref={inputRef}
      data-remote-browser-ime=""
      aria-label={ariaLabel}
      tabIndex={-1}
      autoCapitalize="off"
      autoCorrect="off"
      autoComplete="off"
      spellCheck={false}
      className="pointer-events-none absolute top-0 left-0 size-px opacity-0"
      onCompositionStart={() => {
        composingRef.current = true;
      }}
      onCompositionEnd={(ev) => {
        composingRef.current = false;
        const committed = sanitizeLiveInputText(ev.data || ev.currentTarget.value);
        ev.currentTarget.value = "";
        if (inControl && committed) onInput({ type: "text", text: committed });
      }}
      onInput={(ev) => {
        const native = ev.nativeEvent as InputEvent;
        if (composingRef.current || native.isComposing) return;
        const value = sanitizeLiveInputText(ev.currentTarget.value);
        ev.currentTarget.value = "";
        if (inControl && value) onInput({ type: "text", text: value });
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
      onKeyDown={(ev) => {
        if (!inControl) return;
        if (composingRef.current || ev.nativeEvent.isComposing || ev.key === "Process" || ev.keyCode === 229) {
          return;
        }
        if ((ev.metaKey || ev.ctrlKey) && ev.key.toLowerCase() === "v") return;
        const input = buildLiveKeyInputEvent("down", ev);
        if (!input) return;
        ev.preventDefault();
        ev.stopPropagation();
        onInput(input);
      }}
      onKeyUp={(ev) => {
        if (!inControl) return;
        if (composingRef.current || ev.nativeEvent.isComposing || ev.key === "Process" || ev.keyCode === 229) {
          return;
        }
        const input = buildLiveKeyInputEvent("up", ev);
        if (!input) return;
        ev.preventDefault();
        ev.stopPropagation();
        onInput(input);
      }}
    />
  );
}
