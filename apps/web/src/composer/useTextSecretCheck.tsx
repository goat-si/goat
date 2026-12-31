// The key check for a plain text box whose text goes to an agent: the same bar as above the composer.
import { useId, useRef, useState, type ReactNode } from "react";
import { flushSync } from "react-dom";
import { useLatestRef, useStableCallback } from "../lib/useLatest.ts";
import { ComposerSecretTraySlot } from "./ComposerSecretTraySlot.tsx";
import type { SecretDestination } from "./composerSecretScope.ts";
import { dropSecretShield, dropWaitingMessage, type ShieldRelease } from "./composerSecretShield.ts";
import { holdText } from "./composerSendCheck.ts";

interface TextSecretCheck<How> {
  /** Stands above the box, and outside a form: it is one itself. */
  readonly bar: ReactNode;
  /** The ref of the box, when it has one. */
  readonly box: (element: HTMLTextAreaElement | null) => void;
  /** For what the person types. The bar goes when the text is not the one that was asked about any more. */
  readonly write: (text: string) => void;
  /** Sends at once, or after the person decided about a key. Nothing happens while canSend says no. */
  readonly send: (how: How) => void;
}

export function useTextSecretCheck<How = void>({ text, setText, canSend, send, destination, focusEnd = false }: {
  readonly text: string;
  readonly setText: (text: string) => void;
  /** Asked at the click, while the bar waits and right before sending, because everything around the text can change meanwhile. */
  readonly canSend: (how: How) => boolean;
  /** Sends the text of the last render. It can run long after the person asked for it. */
  readonly send: (how: How) => void;
  readonly destination: SecretDestination;
  /** The box opens with the cursor behind its text. */
  readonly focusEnd?: boolean;
}): TextSecretCheck<How> {
  const scopeKey = "edit:text:" + useId();
  const [asked, setAsked] = useState<{ readonly text: string; readonly how: How } | null>(null);
  const waits = asked !== null && asked.text === text;
  const ready = waits && canSend(asked.how);
  const latest = useLatestRef({ text, ready });
  const sendNow = useStableCallback((how: How) => { if (canSend(how)) send(how); });
  const element = useRef<HTMLTextAreaElement | null>(null);
  const [box] = useState(() => (opened: HTMLTextAreaElement | null) => {
    element.current = opened;
    if (!opened || !focusEnd) return;
    opened.focus();
    opened.setSelectionRange(opened.value.length, opened.value.length);
  });
  // The place of the bar is always there, also where the text has no box, so that a wait ends with it.
  const [place] = useState(() => (opened: HTMLElement | null) => (opened ? () => dropSecretShield(scopeKey) : undefined));
  const insert: ShieldRelease = (decision) => {
    element.current?.focus();
    if (!latest.current.ready || decision.inMessage?.was !== latest.current.text) return false;
    // The message goes out right after this, from the state that the box then has.
    flushSync(() => setText(decision.text));
    return true;
  };
  return {
    bar: <div ref={place} className="contents">{waits ? <ComposerSecretTraySlot scopeKey={scopeKey} disabled={!ready} destination={destination} onInsertText={insert} /> : null}</div>,
    box,
    write: (next) => {
      dropWaitingMessage(scopeKey);
      setText(next);
    },
    send: (how) => {
      if (!canSend(how)) return;
      if (holdText(scopeKey, () => latest.current.text, () => sendNow(how))) setAsked({ text, how });
      else sendNow(how);
    },
  };
}
