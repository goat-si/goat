import type { WebLocale } from "../i18n/index.ts";
import { consumeEscape, escapeOwnedAbove } from "../ui-state/escapeStack.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import {
  detectSpeechLocale,
  markdownToSpokenText,
  selectSpeechVoice,
  splitSpeechChunks,
} from "./markdownToSpeech.ts";

export interface ReadAloudUtterance {
  text: string;
  lang: string;
  voice: SpeechSynthesisVoice | null;
  rate: number;
  onstart: (() => void) | null;
  onend: (() => void) | null;
  onerror: ((event: { readonly error?: string }) => void) | null;
}

export interface SpeechSynthesisLike {
  speak(utterance: ReadAloudUtterance): void;
  cancel(): void;
  getVoices(): readonly SpeechSynthesisVoice[];
}

export interface ReadAloudDeps {
  readonly getSpeechSynthesis?: () => SpeechSynthesisLike | null;
  readonly createUtterance?: ((text: string) => ReadAloudUtterance) | null;
}

export interface ReadAloudSpeakOptions {
  readonly locale: WebLocale;
  readonly scopeKey: string;
  readonly codeBlockSummary?: (language: string | null) => string;
}

export interface ReadAloudSnapshot {
  readonly activeId: string | null;
  readonly status: "idle" | "speaking";
  readonly errorId: string | null;
}

export type ReadAloudSpeakResult = "started" | "empty" | "unavailable" | "error";

export interface ReadAloudManager {
  isSupported(): boolean;
  getSnapshot(): ReadAloudSnapshot;
  subscribe(scopeKey: string, listener: () => void): () => void;
  speak(messageId: string, markdown: string, options: ReadAloudSpeakOptions): ReadAloudSpeakResult;
  stop(messageId?: string): void;
  toggle(messageId: string, markdown: string, options: ReadAloudSpeakOptions): ReadAloudSpeakResult | "stopped";
}

const IDLE_SNAPSHOT: ReadAloudSnapshot = Object.freeze({
  activeId: null,
  status: "idle",
  errorId: null,
});

function defaultGetSpeechSynthesis(): SpeechSynthesisLike | null {
  if (typeof window === "undefined" || !("speechSynthesis" in window) || !window.speechSynthesis) {
    return null;
  }
  return window.speechSynthesis as unknown as SpeechSynthesisLike;
}

function defaultCreateUtterance(text: string): ReadAloudUtterance {
  return new SpeechSynthesisUtterance(text) as unknown as ReadAloudUtterance;
}

/**
 * Single active Web Speech utterance manager (zero external API egress).
 * Integrates with GOAT 2's Tier 4 Escape stack (capture phase + `escapeOwnedAbove` + `consumeEscape`).
 * Tracks subscribers by thread `scopeKey` and defers unmount stop to a microtask so React 19
 * StrictMode double-mounts, row-meta swaps, and same-thread virtualizer scroll-off survive while
 * thread navigation or standalone unmount stops audio cleanly with zero `useEffect`.
 */
export function createReadAloudManager(deps?: ReadAloudDeps): ReadAloudManager {
  const getSynth = deps?.getSpeechSynthesis ?? defaultGetSpeechSynthesis;
  const makeUtterance =
    deps && "createUtterance" in deps
      ? deps.createUtterance ?? null
      : typeof SpeechSynthesisUtterance !== "undefined"
        ? defaultCreateUtterance
        : null;

  let snapshot: ReadAloudSnapshot = IDLE_SNAPSHOT;
  let activeScopeKey: string | null = null;
  let sessionToken = 0;
  // Retain active utterance reference to prevent Chromium from GC'ing it mid-playback before onend.
  let activeUtterance: ReadAloudUtterance | null = null;
  let escapeBound = false;

  const listeners = new Set<() => void>();
  const scopeCounts = new Map<string, number>();

  const emit = () => {
    for (const listener of listeners) {
      listener();
    }
  };

  const setSnapshot = (next: ReadAloudSnapshot) => {
    if (
      snapshot.activeId === next.activeId &&
      snapshot.status === next.status &&
      snapshot.errorId === next.errorId
    ) {
      return;
    }
    snapshot = Object.freeze(next);
    emit();
  };

  const onEscapeKeyDown = (event: KeyboardEvent) => {
    if (
      event.key !== "Escape" ||
      event.defaultPrevented ||
      event.metaKey ||
      event.ctrlKey ||
      event.altKey ||
      event.shiftKey ||
      isImeComposingEvent(event) ||
      escapeOwnedAbove(event.target)
    ) {
      return;
    }
    consumeEscape(event);
    stop();
  };

  const bindEscape = () => {
    if (escapeBound || typeof window === "undefined") return;
    window.addEventListener("keydown", onEscapeKeyDown, true);
    escapeBound = true;
  };

  const unbindEscape = () => {
    if (!escapeBound || typeof window === "undefined") return;
    window.removeEventListener("keydown", onEscapeKeyDown, true);
    escapeBound = false;
  };

  const isSupported = (): boolean => getSynth() !== null && makeUtterance !== null;

  const stop = (messageId?: string): void => {
    if (messageId !== undefined && snapshot.activeId !== messageId) return;
    sessionToken += 1;
    activeUtterance = null;
    activeScopeKey = null;
    unbindEscape();
    const synth = getSynth();
    if (synth) {
      try {
        synth.cancel();
      } catch {
        // Ignore synth cancellation errors when engine is torn down.
      }
    }
    setSnapshot(IDLE_SNAPSHOT);
  };

  const speak = (
    messageId: string,
    markdown: string,
    options: ReadAloudSpeakOptions,
  ): ReadAloudSpeakResult => {
    const synth = getSynth();
    if (!synth || !makeUtterance) {
      setSnapshot(IDLE_SNAPSHOT);
      return "unavailable";
    }

    const spoken = markdownToSpokenText(markdown, {
      ...(options.codeBlockSummary ? { codeBlockSummary: options.codeBlockSummary } : {}),
    });
    if (!spoken) {
      stop();
      return "empty";
    }

    const chunks = splitSpeechChunks(spoken);
    if (chunks.length === 0) {
      stop();
      return "empty";
    }

    const token = ++sessionToken;
    activeUtterance = null;
    try {
      synth.cancel();
    } catch {
      // Continue into speaking next utterance.
    }

    const lang = detectSpeechLocale(spoken, options.locale);
    activeScopeKey = options.scopeKey;
    bindEscape();
    setSnapshot({ activeId: messageId, status: "speaking", errorId: null });

    const speakChunkAt = (index: number): boolean => {
      if (token !== sessionToken) return false;
      const chunkText = chunks[index];
      if (!chunkText) {
        activeUtterance = null;
        activeScopeKey = null;
        unbindEscape();
        setSnapshot(IDLE_SNAPSHOT);
        return true;
      }

      try {
        const utterance = makeUtterance(chunkText);
        utterance.lang = lang;
        // Read voices fresh each chunk so late-loading browser voices apply without caching [].
        const voices = synth.getVoices();
        const voice = selectSpeechVoice(voices, lang);
        if (voice) utterance.voice = voice;

        utterance.onend = () => {
          if (token !== sessionToken) return;
          speakChunkAt(index + 1);
        };

        utterance.onerror = (event) => {
          if (token !== sessionToken) return;
          const code = event?.error ?? "";
          activeUtterance = null;
          activeScopeKey = null;
          unbindEscape();
          if (code === "canceled" || code === "interrupted") {
            setSnapshot(IDLE_SNAPSHOT);
            return;
          }
          setSnapshot({ activeId: null, status: "idle", errorId: messageId });
        };

        activeUtterance = utterance;
        synth.speak(utterance);
        return true;
      } catch {
        activeUtterance = null;
        activeScopeKey = null;
        unbindEscape();
        setSnapshot({ activeId: null, status: "idle", errorId: messageId });
        return false;
      }
    };

    return speakChunkAt(0) ? "started" : "error";
  };

  const toggle = (
    messageId: string,
    markdown: string,
    options: ReadAloudSpeakOptions,
  ): ReadAloudSpeakResult | "stopped" => {
    if (snapshot.activeId === messageId && snapshot.status === "speaking") {
      stop(messageId);
      return "stopped";
    }
    return speak(messageId, markdown, options);
  };

  const subscribe = (scopeKey: string, listener: () => void): (() => void) => {
    let active = true;
    listeners.add(listener);
    scopeCounts.set(scopeKey, (scopeCounts.get(scopeKey) ?? 0) + 1);
    return () => {
      if (!active) return;
      active = false;
      listeners.delete(listener);
      const nextCount = (scopeCounts.get(scopeKey) ?? 1) - 1;
      if (nextCount <= 0) {
        scopeCounts.delete(scopeKey);
        if (activeScopeKey === scopeKey) {
          queueMicrotask(() => {
            if ((scopeCounts.get(scopeKey) ?? 0) === 0 && activeScopeKey === scopeKey) {
              stop();
            }
          });
        }
      } else {
        scopeCounts.set(scopeKey, nextCount);
      }
    };
  };

  return {
    isSupported,
    getSnapshot: () => snapshot,
    subscribe,
    speak,
    stop,
    toggle,
  };
}

export const defaultReadAloudManager: ReadAloudManager = createReadAloudManager();
