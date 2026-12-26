// Settings > Bots (S2e): pure rules for the bot picker and the edit cards. The host enforces the same limits
// (goat2-host-core bot/commands.rs update_bot_with_memory_isolation, delete_bot); these only say so before sending.
import type { BotFace, BotProfile } from "@goat2/contracts-rs";
import { getWebLocale, webT } from "../../i18n/index.ts";

/** v1 BotInstructions: at most 16,384 characters (contract) and 16,384 UTF-8 bytes (host bot store). */
export const INSTRUCTIONS_MAX = 16384;
export const formatCount = (n: number): string => new Intl.NumberFormat(getWebLocale()).format(n);

export interface OrderedBots {
  readonly main: BotProfile | null;
  readonly active: ReadonlyArray<BotProfile>;
  readonly archived: ReadonlyArray<BotProfile>;
}

const byName = (a: BotProfile, b: BotProfile) => a.name.localeCompare(b.name) || a.botId.localeCompare(b.botId);

/** The picker's order: the main bot, then active member bots, then archived ones (folded), each by name. */
export function orderBots(bots: Readonly<Record<string, BotProfile>>): OrderedBots {
  const all = Object.values(bots);
  const main = all.find((b) => b.role === "main") ?? null;
  const members = all.filter((b) => b !== main);
  return {
    main,
    active: members.filter((b) => !b.archivedAt).sort(byName),
    archived: members.filter((b) => Boolean(b.archivedAt)).sort(byName),
  };
}

/** The bot a link names, or the main bot when the link names none or a bot that is gone. */
export function resolveBot(bots: Readonly<Record<string, BotProfile>>, botId: string | null): BotProfile | null {
  const named = botId ? bots[botId] : undefined;
  if (named) return named;
  const ordered = orderBots(bots);
  return ordered.main ?? ordered.active[0] ?? ordered.archived[0] ?? null;
}

export const characterCount = (text: string): number => Array.from(text).length;
export const utf8Bytes = (text: string): number => new TextEncoder().encode(text).length;

/** Why these instructions cannot be saved, or null when they fit. */
export function instructionsProblem(text: string): string | null {
  const chars = characterCount(text);
  if (chars > INSTRUCTIONS_MAX) return webT("settings.bot.instructions.tooLongChars", { count: formatCount(chars), max: formatCount(INSTRUCTIONS_MAX) });
  const bytes = utf8Bytes(text);
  if (bytes > INSTRUCTIONS_MAX) return webT("settings.bot.instructions.tooLongBytes", { count: formatCount(bytes), max: formatCount(INSTRUCTIONS_MAX) });
  return null;
}

export interface IdentityDraft {
  readonly name: string;
  readonly purpose: string;
  readonly face: BotFace;
}

/** One touched field: what the person typed and the host value it started from. */
export interface FieldEdit<T> {
  readonly value: T;
  readonly base: T;
}

/** The identity fields the person touched; untouched fields follow the host's profile. */
export interface IdentityEdits {
  readonly name?: FieldEdit<string>;
  readonly purpose?: FieldEdit<string>;
  readonly face?: FieldEdit<BotFace>;
}

/** Unsaved edits of one bot, kept across bot switches until saved or discarded, and the edits a running save sent:
 * an edit typed while that save runs is measured against the sent value, the one the host holds once it succeeds. */
export interface BotDrafts {
  readonly identity?: IdentityEdits;
  readonly instructions?: FieldEdit<string>;
  readonly identitySent?: IdentityEdits;
  readonly instructionsSent?: FieldEdit<string>;
}

const sameFace = (a: BotFace, b: BotFace) =>
  a.shape === b.shape &&
  a.color === b.color &&
  a.goat === b.goat &&
  (a.imageUrl ?? null) === (b.imageUrl ?? null) &&
  (a.imageCrop ?? null) === (b.imageCrop ?? null);
const sameText = (a: string, b: string) => a.trim() === b.trim();

/**
 * The edit that still counts against the host's live value: a real change from where it started, or a change back while
 * the host still shows that start (so typing is never cut). A change back after the host moved follows the host, so it
 * can never be sent over a change another client made.
 */
export function liveEdit<T>(edit: FieldEdit<T> | undefined, live: T, same: (a: T, b: T) => boolean): FieldEdit<T> | undefined {
  if (!edit) return undefined;
  if (!same(edit.value, edit.base)) return edit;
  return same(edit.base, live) ? edit : undefined;
}

const liveName = (p: BotProfile, e: IdentityEdits | undefined) => liveEdit(e?.name, p.name, sameText);
const livePurpose = (p: BotProfile, e: IdentityEdits | undefined) => liveEdit(e?.purpose, p.purpose, sameText);
const liveFace = (p: BotProfile, e: IdentityEdits | undefined) => liveEdit(e?.face, p.face, sameFace);

export function identityValue(profile: BotProfile, edits: IdentityEdits | undefined): IdentityDraft {
  return {
    name: liveName(profile, edits)?.value ?? profile.name,
    purpose: livePurpose(profile, edits)?.value ?? profile.purpose,
    face: liveFace(profile, edits)?.value ?? profile.face,
  };
}

/** Applies typed identity values, each remembering the host value it started from (the sent value while a save of that
 * field runs). */
export function editIdentity(profile: BotProfile, edits: IdentityEdits | undefined, patch: Partial<IdentityDraft>, sent?: IdentityEdits): IdentityEdits {
  const next: { -readonly [K in keyof IdentityEdits]: IdentityEdits[K] } = {};
  const name = liveName(profile, edits), purpose = livePurpose(profile, edits), face = liveFace(profile, edits);
  if (name) next.name = name;
  if (purpose) next.purpose = purpose;
  if (face) next.face = face;
  if (patch.name !== undefined) next.name = { value: patch.name, base: sent?.name ? sent.name.value : name?.base ?? profile.name };
  if (patch.purpose !== undefined) next.purpose = { value: patch.purpose, base: sent?.purpose ? sent.purpose.value : purpose?.base ?? profile.purpose };
  if (patch.face !== undefined) next.face = { value: patch.face, base: sent?.face ? sent.face.value : face?.base ?? profile.face };
  return next;
}

/** The update_bot fields the person really changed (names and purposes compared trimmed). */
export function identityChanges(profile: BotProfile, edits: IdentityEdits | undefined): { name?: string; purpose?: string; face?: BotFace } {
  const name = liveName(profile, edits)?.value.trim();
  const purpose = livePurpose(profile, edits)?.value.trim();
  const face = liveFace(profile, edits)?.value;
  return {
    ...(name !== undefined && name !== profile.name ? { name } : {}),
    ...(purpose !== undefined && purpose !== profile.purpose ? { purpose } : {}),
    ...(face !== undefined && !sameFace(face, profile.face) ? { face } : {}),
  };
}

/** The live edits of the fields a save sends. */
export function sentIdentityEdits(profile: BotProfile, edits: IdentityEdits | undefined, changes: ReturnType<typeof identityChanges>): IdentityEdits {
  const name = liveName(profile, edits), purpose = livePurpose(profile, edits), face = liveFace(profile, edits);
  return {
    ...("name" in changes && name ? { name } : {}),
    ...("purpose" in changes && purpose ? { purpose } : {}),
    ...("face" in changes && face ? { face } : {}),
  };
}

/** A refused save: edits typed while it ran were measured against the sent value, which the host never took; measure
 * them against the value they started from again. */
export function rebaseRefusedIdentity(current: IdentityEdits | undefined, sent: IdentityEdits): IdentityEdits | undefined {
  if (!current) return current;
  const next: { -readonly [K in keyof IdentityEdits]: IdentityEdits[K] } = { ...current };
  if (next.name && sent.name && next.name !== sent.name && next.name.base === sent.name.value) next.name = { ...next.name, base: sent.name.base };
  if (next.purpose && sent.purpose && next.purpose !== sent.purpose && next.purpose.base === sent.purpose.value) next.purpose = { ...next.purpose, base: sent.purpose.base };
  if (next.face && sent.face && next.face !== sent.face && next.face.base === sent.face.value) next.face = { ...next.face, base: sent.face.base };
  return next;
}

export function rebaseRefusedInstructions(current: FieldEdit<string> | undefined, sent: FieldEdit<string>): FieldEdit<string> | undefined {
  return current && current !== sent && current.base === sent.value ? { ...current, base: sent.base } : current;
}

/** Drops the edits a save sent and the host took; anything typed after the save started stays. */
export function settleIdentityEdits(current: IdentityEdits | undefined, submitted: IdentityEdits): IdentityEdits | undefined {
  if (!current) return current;
  const next: { -readonly [K in keyof IdentityEdits]: IdentityEdits[K] } = { ...current };
  for (const key of Object.keys(submitted) as Array<keyof IdentityEdits>) {
    if (next[key] === submitted[key]) delete next[key];
  }
  return Object.keys(next).length > 0 ? next : undefined;
}

/** The host's value moved to something else while this edit was in work (not by the save that is running). */
export function changedMeanwhile<T>(edit: FieldEdit<T> | undefined, live: T, same: (a: T, b: T) => boolean): boolean {
  return edit !== undefined && !same(edit.value, edit.base) && !same(edit.base, live) && !same(edit.value, live);
}
export const identityChangedMeanwhile = (p: BotProfile, e: IdentityEdits | undefined): boolean =>
  changedMeanwhile(e?.name, p.name, sameText) || changedMeanwhile(e?.purpose, p.purpose, sameText) || changedMeanwhile(e?.face, p.face, sameFace);
export const instructionsChangedMeanwhile = (p: BotProfile, e: FieldEdit<string> | undefined): boolean =>
  changedMeanwhile(e, p.instructions ?? "", (a, b) => a === b);

/** Instructions compare exactly: whitespace in them is content. */
export const liveInstructions = (profile: BotProfile, edit: FieldEdit<string> | undefined) =>
  liveEdit(edit, profile.instructions ?? "", (a, b) => a === b);

/** One bot's draft field updated (`undefined` drops the field); the other bots' drafts stay as they are. */
export function updateBotDraft<K extends keyof BotDrafts>(
  all: Readonly<Record<string, BotDrafts>>,
  id: string,
  key: K,
  update: (current: BotDrafts[K] | undefined) => BotDrafts[K] | undefined,
): Readonly<Record<string, BotDrafts>> {
  const { [key]: current, ...rest } = all[id] ?? {};
  const next = update(current as BotDrafts[K] | undefined);
  return { ...all, [id]: next === undefined ? rest : { ...rest, [key]: next } };
}

export function hasUnsavedDrafts(profile: BotProfile, drafts: BotDrafts | undefined): boolean {
  if (!drafts) return false;
  if (Object.keys(identityChanges(profile, drafts.identity)).length > 0) return true;
  const instructions = liveInstructions(profile, drafts.instructions);
  return instructions !== undefined && instructions.value !== (profile.instructions ?? "");
}
