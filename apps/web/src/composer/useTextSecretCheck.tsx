// The key check for a plain text box whose text goes to an agent: the same bar as above the composer.
import { useId, useRef, useState, type ReactNode } from "react";
import { useLatestRef } from "../lib/useLatest.ts";
import { ComposerSecretTraySlot } from "./ComposerSecretTraySlot.tsx";
import type { SecretDestination } from "./composerSecretScope.ts";
import { dropSecretShield, dropWaitingMessage, type ShieldRelease } from "./composerSecretShield.ts";
import { holdText } from "./composerSendCheck.ts";

interface TextSecretCheck {
  /** Stands above the box. */
  readonly bar: ReactNode;
  /** The ref of the box, which gets the focus when it opens. */
  readonly box: (element: HTMLTextAreaElement | null) => (() => void) | undefined;
  /** For every change that the person makes: the text is not the one that was asked about any more. */
  readonly changed: () => void;
  /** Sends at once, or after the person decided about a key. The callback has to be stable: it can run much later. */
  readonly send: (sendText: (text: string) => void) => void;
}

export function useTextSecretCheck({ text, setText, disabled, destination }: {
  readonly text: string;
  readonly setText: (text: string) => void;
  /** The text cannot go out now. A decision waits until it can. */
  readonly disabled: boolean;
  readonly destination: SecretDestination;
}): TextSecretCheck {
  const scopeKey = "edit:text:" + useId();
  const latestText = useLatestRef(text);
  // What the bar made of the text. It goes out before the next render has it.
  const decidedText = useRef<string | null>(null);
  const element = useRef<HTMLTextAreaElement | null>(null);
  const [box] = useState(() => (opened: HTMLTextAreaElement | null) => {
    element.current = opened;
    if (!opened) return undefined;
    opened.focus();
    opened.setSelectionRange(opened.value.length, opened.value.length);
    return () => dropSecretShield(scopeKey);
  });
  const insert: ShieldRelease = (decision) => {
    element.current?.focus();
    if (decision.inMessage?.was !== latestText.current) return false;
    decidedText.current = decision.text;
    setText(decision.text);
    return true;
  };
  return {
    bar: <ComposerSecretTraySlot scopeKey={scopeKey} disabled={disabled} destination={destination} onInsertText={insert} />,
    box,
    changed: () => dropWaitingMessage(scopeKey),
    send: (sendText) => {
      decidedText.current = null;
      if (!holdText(scopeKey, () => latestText.current, () => sendText(decidedText.current ?? latestText.current))) sendText(text);
    },
  };
}
