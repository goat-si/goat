// Lane T3's terminal protocol facts, read without depending on T3 having landed (owner sync 2026-12-14): the host adds
// `terminal_status.programState` (OSC 7501: idle | working | done | blocked | error) and `terminal_resized.leads`
// (whether this host's shared attach leads the PTY size), and apps/web/src/state/terminal.ts exposes them as
// `terminalProtocolAtom(threadId, terminalId)`. Until that export exists every terminal reads as "no facts", so the
// sidebar shows no program label and no Fit pill; once it lands both light up with no change here.
import { useSyncExternalStore } from "react";
import type { Atom } from "effect/reactivity";
import { appAtomRegistry } from "../rpc/atomRegistry.ts";
import * as terminalState from "../state/terminal.ts";

export type TerminalProgramStateKind = "idle" | "working" | "done" | "blocked" | "error";
export type TerminalBlockedKind = "permission" | "question" | "auth";

export interface TerminalProgramState {
  readonly state: TerminalProgramStateKind;
  readonly blockedKind?: TerminalBlockedKind;
  readonly title?: string;
  readonly message?: string;
  /** 0..100 when the program reports progress. */
  readonly progress?: number;
  readonly revision?: number;
}

export interface TerminalProtocolFacts {
  readonly programState?: TerminalProgramState;
  /** false: another client leads the PTY grid (another device sized it); true: this one does; absent: not reported. */
  readonly leads?: boolean;
}

export const NO_PROTOCOL_FACTS: TerminalProtocolFacts = Object.freeze({});

type ProtocolAtomFactory = (threadId: string, terminalId: string) => Atom.Atom<unknown>;

const PROGRAM_STATES: ReadonlySet<string> = new Set(["idle", "working", "done", "blocked", "error"]);
const BLOCKED_KINDS: ReadonlySet<string> = new Set(["permission", "question", "auth"]);
const isRecord = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null;

/** The module's `terminalProtocolAtom` when it has one (T3 landed), else null. */
export function protocolAtomFactory(module: object): ProtocolAtomFactory | null {
  const candidate = (module as { readonly terminalProtocolAtom?: unknown }).terminalProtocolAtom;
  return typeof candidate === "function" ? (candidate as ProtocolAtomFactory) : null;
}

function text(value: unknown, max: number): string | undefined {
  return typeof value === "string" && value.trim() !== "" ? value.trim().slice(0, max) : undefined;
}

/** Validates whatever the atom holds (it may be an AsyncResult-free plain object or a newer shape): unknown fields drop. */
export function readProtocolFacts(value: unknown): TerminalProtocolFacts {
  if (!isRecord(value)) return NO_PROTOCOL_FACTS;
  const leads = typeof value.leads === "boolean" ? value.leads : undefined;
  const raw = value.programState;
  let programState: TerminalProgramState | undefined;
  if (isRecord(raw) && typeof raw.state === "string" && PROGRAM_STATES.has(raw.state)) {
    const title = text(raw.title, 192);
    const message = text(raw.message, 2048);
    const progress = typeof raw.progress === "number" && Number.isFinite(raw.progress) ? Math.max(0, Math.min(100, Math.round(raw.progress))) : undefined;
    programState = {
      state: raw.state as TerminalProgramStateKind,
      ...(typeof raw.blockedKind === "string" && BLOCKED_KINDS.has(raw.blockedKind) ? { blockedKind: raw.blockedKind as TerminalBlockedKind } : {}),
      ...(title !== undefined ? { title } : {}),
      ...(message !== undefined ? { message } : {}),
      ...(progress !== undefined ? { progress } : {}),
      ...(typeof raw.revision === "number" && Number.isFinite(raw.revision) ? { revision: raw.revision } : {}),
    };
  }
  if (leads === undefined && programState === undefined) return NO_PROTOCOL_FACTS;
  return { ...(programState ? { programState } : {}), ...(leads !== undefined ? { leads } : {}) };
}

const factory = protocolAtomFactory(terminalState);
const noSubscribe = () => () => {};
const none = () => NO_PROTOCOL_FACTS;
const cache = new Map<string, { readonly raw: unknown; readonly facts: TerminalProtocolFacts }>();

function snapshotOf(atom: Atom.Atom<unknown>, key: string): TerminalProtocolFacts {
  const raw = appAtomRegistry.get(atom);
  const cached = cache.get(key);
  if (cached && cached.raw === raw) return cached.facts;
  const facts = readProtocolFacts(raw);
  cache.set(key, { raw, facts });
  return facts;
}

/** One terminal's program state and size leadership (both absent until lane T3 lands). */
export function useTerminalProtocol(threadId: string, terminalId: string): TerminalProtocolFacts {
  const atom = factory ? factory(threadId, terminalId) : null;
  const key = threadId + "\n" + terminalId;
  return useSyncExternalStore(
    atom ? (listener) => appAtomRegistry.subscribe(atom, listener) : noSubscribe,
    atom ? () => snapshotOf(atom, key) : none,
    none,
  );
}

/** A non-hook read for list rendering that already re-renders on runtime changes. */
export function terminalProtocolOf(threadId: string, terminalId: string): TerminalProtocolFacts {
  if (!factory) return NO_PROTOCOL_FACTS;
  return snapshotOf(factory(threadId, terminalId), threadId + "\n" + terminalId);
}
