// Text that waits for a decision because it holds a key: a paste that is not in the editor yet, or a message that was not
// sent yet. The text and its keys live only in this module's memory. Snapshots carry names and masked previews.
import { useSyncExternalStore } from "react";
import { subscribeToSet } from "../lib/subscribeToSet.ts";
import type { WebTranslationKey } from "../i18n/index.ts";
import type { SecretChipAttrs } from "./composerSecretRef.ts";
import { knownSiteOf } from "./composerSecretSite.ts";
import type { ComposerSecretMatch } from "./composerSecretIsolation.ts";

export interface ShieldedKey {
  readonly name: string;
  readonly categoryKey: WebTranslationKey;
  readonly maskedPreview: string;
  /** The site that the shape of the key names, or empty. */
  readonly site: string;
}

export interface SecretShield {
  readonly id: string;
  readonly purpose: "paste" | "send";
  readonly keys: ReadonlyArray<ShieldedKey>;
}

interface Waiting {
  readonly text: string;
  readonly matches: ReadonlyArray<ComposerSecretMatch>;
  readonly asPlainText: boolean;
  /** Only for a message: sends it again, once its keys are decided. */
  readonly resend?: () => void;
}

export interface ShieldDecision {
  readonly text: string;
  /** For the references that the text now names. */
  readonly chips: ReadonlyArray<SecretChipAttrs>;
  readonly asPlainText: boolean;
  /** The text stands in the message already. Only these parts of it change, and only while it is still the same. */
  readonly inMessage?: { readonly was: string; readonly parts: ReadonlyArray<{ readonly start: number; readonly end: number; readonly text: string }> };
}

/** Puts the decided text into the message. False while the composer takes no text, and then the text keeps waiting. */
export type ShieldRelease = (decision: ShieldDecision) => boolean;

/** What a save or hold already reached, for a retry. It ends with the wait. */
interface Progress {
  readonly chips: Map<string, SecretChipAttrs>;
  readonly requestIds: Map<string, string>;
  /** The machine that has the saved ones. */
  savedOn?: string | undefined;
}

const progress = new Map<string, Progress>();
/** In the order they came. The person decides about the first. */
const shields = new Map<string, ReadonlyArray<SecretShield>>();
const waiting = new Map<string, Waiting>();
const listeners = new Set<() => void>();
const subscribe = subscribeToSet(listeners);
let sequence = 0;
/** Pastes that are still being checked for keys. */
const checking = new Set<{ readonly scopeKey: string }>();
/** Keys that the person let through as text, by composer, so that sending does not ask about them again. */
const letThrough = new Map<string, Set<string>>();

function emit(): void {
  for (const listener of listeners) listener();
}

export function raiseSecretShield(scopeKey: string, purpose: SecretShield["purpose"], held: Waiting): void {
  const id = "shield_" + (sequence += 1);
  const keys = new Map(held.matches.map((match) => [match.rawValue, { name: match.suggestedName, categoryKey: match.categoryKey, maskedPreview: match.maskedPreview, site: knownSiteOf(match.rawValue) }]));
  waiting.set(id, held);
  shields.set(scopeKey, [...(shields.get(scopeKey) ?? []), { id, purpose, keys: [...keys.values()] }]);
  emit();
}

/** For a paste whose check takes a moment. The answer says whether the composer stayed open until then. */
export function beginShieldCheck(scopeKey: string): () => boolean {
  const check = { scopeKey };
  checking.add(check);
  return () => checking.delete(check);
}

/** Ends one wait, or every wait and check of a composer that closes. The text is gone. */
export function dropSecretShield(scopeKey: string, shieldId?: string): void {
  if (shieldId === undefined) {
    letThrough.delete(scopeKey);
    for (const check of checking) if (check.scopeKey === scopeKey) checking.delete(check);
  }
  const all = shields.get(scopeKey) ?? [];
  const kept = shieldId === undefined ? [] : all.filter((shield) => shield.id !== shieldId);
  if (kept.length === all.length) return;
  for (const shield of all) {
    if (kept.includes(shield)) continue;
    waiting.delete(shield.id);
    progress.delete(shield.id);
  }
  if (kept.length > 0) shields.set(scopeKey, kept);
  else shields.delete(scopeKey);
  emit();
}

export function useSecretShield(scopeKey: string): SecretShield | null {
  return useSyncExternalStore(subscribe, () => shields.get(scopeKey)?.[0] ?? null, () => null);
}

/** The message that waits to be sent, if one does. */
export function waitingMessage(scopeKey: string): string | null {
  const shield = shields.get(scopeKey)?.find((candidate) => candidate.purpose === "send");
  return shield ? (waiting.get(shield.id)?.text ?? null) : null;
}

/** Another way to send the same message was used last, for example to the main thread. */
export function resendInstead(scopeKey: string, resend: () => void): void {
  const shield = shields.get(scopeKey)?.find((candidate) => candidate.purpose === "send");
  const held = shield && waiting.get(shield.id);
  if (held) waiting.set(shield.id, { ...held, resend });
}

/** The message changed, so sending asks again. */
export function dropWaitingMessage(scopeKey: string): void {
  const shield = shields.get(scopeKey)?.find((candidate) => candidate.purpose === "send");
  if (shield) dropSecretShield(scopeKey, shield.id);
}

export function wasLetThrough(scopeKey: string, value: string): boolean {
  return letThrough.get(scopeKey)?.has(value) === true;
}

export function isShieldWaiting(shieldId: string): boolean {
  return waiting.has(shieldId);
}

/** Every key's value by its name, for the moment it is saved, held or filled in. Callers must not keep it in component state. */
export function shieldedValues(shieldId: string): ReadonlyMap<string, string> {
  return new Map(waiting.get(shieldId)?.matches.map((match) => [match.suggestedName, match.rawValue]));
}

export function shieldProgress(shieldId: string): Progress {
  const known = progress.get(shieldId) ?? { chips: new Map(), requestIds: new Map() };
  if (waiting.has(shieldId)) progress.set(shieldId, known);
  return known;
}

/** The text with every key replaced by what the function returns for it. */
export function replaceComposerSecrets(
  text: string,
  matches: ReadonlyArray<ComposerSecretMatch>,
  replacement: (match: ComposerSecretMatch) => string,
): string {
  let cursor = 0;
  const parts: string[] = [];
  for (const match of matches) {
    parts.push(text.slice(cursor, match.start), replacement(match));
    cursor = match.end;
  }
  parts.push(text.slice(cursor));
  return parts.join("");
}

/** Releases the text with every key replaced, or as it is without a replacement. False when it still waits, or when a closed composer already ended the wait. */
function settle(scopeKey: string, shieldId: string, insert: ShieldRelease, replacement: ((match: ComposerSecretMatch) => string) | null, chips: ReadonlyArray<SecretChipAttrs> = []): boolean {
  const held = waiting.get(shieldId);
  if (!held) return false;
  const text = replacement ? replaceComposerSecrets(held.text, held.matches, replacement) : held.text;
  const inMessage = held.resend ? { was: held.text, parts: replacement ? held.matches.map((match) => ({ start: match.start, end: match.end, text: replacement(match) })) : [] } : undefined;
  if (text.trim() !== "" && !insert({ text, chips, asPlainText: held.asPlainText, ...(inMessage ? { inMessage } : {}) })) return false;
  dropSecretShield(scopeKey, shieldId);
  held.resend?.();
  return true;
}

/** Releases the text with a chip for every key. Nothing happens while a key has none. */
export function releaseWithChips(scopeKey: string, shieldId: string, insert: ShieldRelease, chips: ReadonlyMap<string, SecretChipAttrs>): boolean {
  if (waiting.get(shieldId)?.matches.some((match) => !chips.has(match.suggestedName))) return false;
  return settle(scopeKey, shieldId, insert, (match) => chips.get(match.suggestedName)?.source ?? "", [...chips.values()]);
}

/** After a key went to an open card: the text around it stays, and a paste of only the key leaves nothing. */
export function releaseAround(scopeKey: string, shieldId: string, insert: ShieldRelease): boolean {
  return settle(scopeKey, shieldId, insert, () => "");
}

export function releaseRedacted(scopeKey: string, shieldId: string, insert: ShieldRelease): boolean {
  return settle(scopeKey, shieldId, insert, (match) => "[REDACTED:" + match.ruleId + "]");
}

/** Only after the person chose to let the key through as text. */
export function releaseAsIs(scopeKey: string, shieldId: string, insert: ShieldRelease): boolean {
  const held = waiting.get(shieldId);
  if (!held) return false;
  const allowed = letThrough.get(scopeKey) ?? new Set<string>();
  const added = held.matches.map((match) => match.rawValue).filter((value) => !allowed.has(value));
  for (const value of added) allowed.add(value);
  letThrough.set(scopeKey, allowed);
  if (settle(scopeKey, shieldId, insert, null)) return true;
  for (const value of added) allowed.delete(value);
  return false;
}
