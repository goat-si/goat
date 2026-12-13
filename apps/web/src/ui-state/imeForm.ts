// #5660: a <form> submits on Enter in a text field by itself (implicit submission), with no Enter handler that the
// ime-enter-guard-missing ratchet could check, so a Korean (any CJK) IME Enter that only ends a composition submitted the
// first-run identity form. These props for the form swallow that Enter:
// - a keydown that is composing (isImeComposingEvent: isComposing, or keyCode 229 as macOS WebKit/Chromium send it, and
//   Safari's Enter right after compositionend);
// - the one plain Enter keydown Chrome on macOS sends again for the same press after compositionend: armed only when
//   compositionend comes while a key is still down, for at most IME_COMMIT_ENTER_WINDOW_MS, and dropped on keyup, any
//   other key, focus leaving a field or a pointer press, so a composition ended by a click or a missed keyup never
//   swallows a later Enter.
// A later Enter submits. The chat composer keeps its own rule (one Enter sends, ComposerPromptEditor.tsx).
import {
  useState,
  type CompositionEvent,
  type FocusEvent,
  type KeyboardEvent,
  type PointerEvent,
} from "react";
import { isImeComposingEvent, type ImeKeyEventLike } from "./ime.ts";

/** How long after compositionend a plain Enter keydown still belongs to the press that ended the composition. */
export const IME_COMMIT_ENTER_WINDOW_MS = 40;

export interface ImeFormKeyEvent extends ImeKeyEventLike {
  readonly key: string;
  readonly timeStamp: number;
  preventDefault(): void;
}

export interface ImeSafeFormProps {
  readonly onKeyDown: (event: ImeFormKeyEvent) => void;
  readonly onKeyUp: () => void;
  readonly onCompositionEnd: (event: { readonly timeStamp: number }) => void;
  readonly onBlur: () => void;
  readonly onPointerDown: () => void;
}

export interface ImeSafeFormHandlers {
  readonly onKeyDown?: (event: KeyboardEvent<HTMLFormElement>) => void;
  readonly onKeyUp?: (event: KeyboardEvent<HTMLFormElement>) => void;
  readonly onCompositionEnd?: (event: CompositionEvent<HTMLFormElement>) => void;
  readonly onBlur?: (event: FocusEvent<HTMLFormElement>) => void;
  readonly onPointerDown?: (event: PointerEvent<HTMLFormElement>) => void;
}

export interface ComposedImeSafeFormProps {
  readonly onKeyDown: (event: KeyboardEvent<HTMLFormElement>) => void;
  readonly onKeyUp: (event: KeyboardEvent<HTMLFormElement>) => void;
  readonly onCompositionEnd: (event: CompositionEvent<HTMLFormElement>) => void;
  readonly onBlur: (event: FocusEvent<HTMLFormElement>) => void;
  readonly onPointerDown: (event: PointerEvent<HTMLFormElement>) => void;
}

export function createImeSafeFormProps(): ImeSafeFormProps {
  let keyDown = false;
  let armedAt: number | null = null;
  const reset = () => {
    keyDown = false;
    armedAt = null;
  };
  return {
    onKeyDown(event) {
      const enter = event.key === "Enter";
      if (isImeComposingEvent(event)) {
        keyDown = true;
        armedAt = null;
        if (enter) event.preventDefault();
        return;
      }
      const commitEnter = enter && armedAt !== null && event.timeStamp - armedAt <= IME_COMMIT_ENTER_WINDOW_MS;
      keyDown = true;
      armedAt = null;
      if (commitEnter) event.preventDefault();
    },
    onKeyUp: reset,
    onCompositionEnd(event) {
      armedAt = keyDown ? event.timeStamp : null;
    },
    onBlur: reset,
    onPointerDown: reset,
  };
}

/** Spread on a <form> whose fields take text: the Enter that ends an IME composition never submits it (#5660). */
export function useImeSafeFormProps(): ImeSafeFormProps;
export function useImeSafeFormProps(handlers: ImeSafeFormHandlers): ComposedImeSafeFormProps;
export function useImeSafeFormProps(handlers?: ImeSafeFormHandlers): ImeSafeFormProps | ComposedImeSafeFormProps {
  const [props] = useState(createImeSafeFormProps);
  if (!handlers) return props;
  return {
    onKeyDown(event: KeyboardEvent<HTMLFormElement>) {
      props.onKeyDown(event);
      handlers.onKeyDown?.(event);
    },
    onKeyUp(event: KeyboardEvent<HTMLFormElement>) {
      props.onKeyUp();
      handlers.onKeyUp?.(event);
    },
    onCompositionEnd(event: CompositionEvent<HTMLFormElement>) {
      props.onCompositionEnd(event);
      handlers.onCompositionEnd?.(event);
    },
    onBlur(event: FocusEvent<HTMLFormElement>) {
      props.onBlur();
      handlers.onBlur?.(event);
    },
    onPointerDown(event: PointerEvent<HTMLFormElement>) {
      props.onPointerDown();
      handlers.onPointerDown?.(event);
    },
  };
}
