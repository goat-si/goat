// Pure host-side frame redaction decision logic shared by CaptureRedaction.ts and RecordingRedaction.ts.
import { isSensitiveField, redactText } from "@goat2/secret-redaction";
import type { CollectedField, CollectedFrame, CollectedText, FrameDecision, FrameVerification } from "./captureRedactionTypes.ts";

export const matchesFilledSecret = (text: string, filledSecrets: ReadonlyArray<string> | undefined): boolean => {
  if (!filledSecrets || filledSecrets.length === 0 || text.length === 0) return false;
  for (const secret of filledSecrets) {
    if (secret.length === 0) continue;
    if (text === secret || (secret.length >= 4 && text.includes(secret))) return true;
  }
  return false;
};

/** Marks every node in an inline text run whose UTF-16 span overlaps a secret across split text nodes. */
export const markSplitSecretNodes = (
  run: ReadonlyArray<CollectedText>,
  filledSecrets: ReadonlyArray<string> | undefined,
  masked: Set<number>,
): void => {
  if (run.length < 2) return;
  const starts: number[] = [];
  const ends: number[] = [];
  let offset = 0;
  const parts: string[] = [];
  for (let i = 0; i < run.length; i += 1) {
    const item = run[i];
    if (!item) continue;
    if (i > 0 && item.leadingSep) {
      parts.push(item.leadingSep);
      offset += item.leadingSep.length;
    }
    starts.push(offset);
    parts.push(item.text);
    offset += item.text.length;
    ends.push(offset);
  }
  const combined = parts.join("");
  if (combined.length === 0) return;

  const markRange = (spanStart: number, spanEnd: number) => {
    for (let i = 0; i < run.length; i += 1) {
      const start = starts[i];
      const end = ends[i];
      const item = run[i];
      if (start !== undefined && end !== undefined && item !== undefined && start < spanEnd && end > spanStart) {
        masked.add(item.index);
      }
    }
  };

  const redacted = redactText(combined);
  if (redacted !== combined) {
    let firstDiff = 0;
    const minLen = Math.min(combined.length, redacted.length);
    while (firstDiff < minLen && combined.charCodeAt(firstDiff) === redacted.charCodeAt(firstDiff)) {
      firstDiff += 1;
    }
    let suffixLen = 0;
    const maxSuffix = minLen - firstDiff;
    while (
      suffixLen < maxSuffix &&
      combined.charCodeAt(combined.length - 1 - suffixLen) === redacted.charCodeAt(redacted.length - 1 - suffixLen)
    ) {
      suffixLen += 1;
    }
    const lastDiff = combined.length - suffixLen;
    if (lastDiff > firstDiff) markRange(firstDiff, lastDiff);
  }

  if (filledSecrets && filledSecrets.length > 0) {
    for (const secret of filledSecrets) {
      if (secret.length === 0) continue;
      if (combined === secret) {
        markRange(0, combined.length);
        continue;
      }
      if (secret.length < 4) continue;
      let from = 0;
      while (from < combined.length) {
        const at = combined.indexOf(secret, from);
        if (at === -1) break;
        markRange(at, at + secret.length);
        from = at + 1;
      }
    }
  }
};

/** Main's decision for one frame, from the shared ruleset plus any thread-filled secrets. */
export const decideFrame = (
  collected: CollectedFrame,
  options?: { readonly filledSecrets?: ReadonlyArray<string> },
): FrameDecision => {
  const maskedTexts = new Set<number>();
  for (const text of collected.texts) {
    if (text.maskedByCss === true || redactText(text.text) !== text.text || matchesFilledSecret(text.text, options?.filledSecrets)) {
      maskedTexts.add(text.index);
    }
  }
  // Check adjacent inline text runs so secrets split across sibling elements (e.g. <span>sk-</span><span>...</span>) are masked.
  let run: CollectedText[] = [];
  let runGroupId: number | undefined;
  let hasRunGroup = false;
  const flushRun = () => {
    if (run.length >= 2) markSplitSecretNodes(run, options?.filledSecrets, maskedTexts);
    run = [];
    hasRunGroup = false;
    runGroupId = undefined;
  };
  for (const text of collected.texts) {
    if (!hasRunGroup) {
      run.push(text);
      runGroupId = text.groupId;
      hasRunGroup = true;
    } else if (text.groupId === runGroupId) {
      run.push(text);
    } else {
      flushRun();
      run.push(text);
      runGroupId = text.groupId;
      hasRunGroup = true;
    }
  }
  flushRun();

  const isPlain = (field: CollectedField): boolean =>
    field.maskedByCss !== true &&
    !isSensitiveField({
      type: field.type,
      autocomplete: field.autocomplete,
      name: field.name,
      id: field.id,
      ariaLabel: field.ariaLabel ?? null,
      placeholder: field.placeholder ?? null,
      title: field.title ?? null,
      label: field.label ?? null,
      value: field.value,
    }) &&
    redactText(field.value) === field.value &&
    !matchesFilledSecret(field.value, options?.filledSecrets);
  const isHiddenEmpty = (field: CollectedField): boolean => field.hiddenEmpty === true && field.value === "";
  const plain = collected.fields.filter((field) => isHiddenEmpty(field) && isPlain(field)).map((field) => field.index);
  const whileEmpty = collected.fields.filter((field) => field.value === "" && isPlain(field) && !isPlain({ ...field, value: "x" })).map((field) => field.index);

  return {
    show: collected.fields.filter((field) => isHiddenEmpty(field) || isPlain(field)).map((field) => field.index),
    mask: collected.texts.filter((text) => maskedTexts.has(text.index)).map((text) => text.index),
    maskAllText: collected.overflow,
    ...(plain.length > 0 ? { plain } : {}),
    ...(whileEmpty.length > 0 ? { whileEmpty } : {}),
  };
};

const KEY = "A1b2C3d4E5f6G7h8I9j0K1l2M3n4P5q6R7s8T9u0";
/** Ways a secret could go on, to see whether text that stops here would become one: characters, then what ends its rule. */
const SECRET_ENDINGS = [KEY, "A1B2C3D4E5F6G7H8", ...['"', "'", "." + KEY].map((end) => KEY + end), "." + KEY, "." + KEY + "." + KEY];
const PASSWORD_IN_URL_ENDING = KEY + "@h.co";
/** Words looked at up to the place a secret may stop: enough for its name, separators and groups of digits. */
const SECRET_WORDS = 12;
/** The most text looked at for one check of one frame. Past it the change is not judged. */
const MAX_SECRET_CHARS = 400_000;
const SECRET_CHARACTER = /[\p{L}\p{N}_=+/~-]/u;
const LETTER_OR_DIGIT = /[\p{L}\p{N}]/u;
/** Where a text ends without the punctuation or the cursor after it. */
const endOf = (text: string, character: RegExp): number => {
  let end = text.length;
  while (end > 0 && !character.test(text.charAt(end - 1))) end -= 1;
  return end;
};

/** The text up to each place a secret could stop: the end, and in and after each word that is not plain prose. */
const secretStarts = (text: string): ReadonlyArray<string> => {
  const starts: number[] = [], found: string[] = [];
  const add = (end: number): void => { if (end > 0) found.push(text.slice(starts.at(-SECRET_WORDS) ?? 0, end)); };
  let before = "";
  for (const { 0: word, index } of text.matchAll(/\S+/g)) {
    starts.push(index);
    // Only a filter for speed: a secret mixes letters with digits, separators or case, is a long number or one in groups, or
    // follows a name for a secret.
    if (
      /[_\-:=@]|[A-Za-z][0-9]|[0-9][A-Za-z]|[a-z][A-Z]|[A-Z]{4}|[0-9]{12}/.test(word) ||
      /^(?:bearer|basic|--?.*|.*[:=]["']?)$/i.test(before) || (/^[0-9]/.test(word) && /^[0-9]{4,6}$/.test(before))
    ) {
      add(index + word.length);
      add(index + endOf(word, SECRET_CHARACTER));
      add(index + endOf(word, LETTER_OR_DIGIT));
      // Digits of a card number end where anything else follows.
      if (/[0-9]{12}|[0-9]{4}-[0-9]{4,6}-/.test(word) || /^[0-9]{4,6}$/.test(before)) for (const { index: at } of word.matchAll(/[0-9](?![0-9])/g)) add(index + at + 1);
      for (const { index: at } of word.matchAll(/["'`,;()[\]{}<>/_]/g)) add(index + at);
    }
    before = word;
  }
  add(text.length);
  add(endOf(text, SECRET_CHARACTER));
  add(endOf(text, LETTER_OR_DIGIT));
  return found;
};

/** Whether `typed` ends inside a secret: a page that types one out shows most of it before any rule matches. */
const endsInsideSecret = (typed: string): boolean => {
  const reachesInto = (whole: string): boolean => {
    const redacted = redactText(whole);
    return redacted !== whole && !redacted.startsWith(typed);
  };
  // "Bearer tokens", "Basic plan", "sk-learn", "npm_config": a few letters after a name that is a word too.
  const prose = /(?:^|[^A-Za-z0-9_-])(?:(?:bearer|basic)\s+|sk-|npm_|hf_|gsk_)[a-z]{1,10}$/i.test(typed);
  if (!prose && SECRET_ENDINGS.some((ending) => reachesInto(typed + ending))) return true;
  // An address that ends in a port could go on into a password as well.
  if (!prose && !/:\/\/[^\s@:]*:[0-9]{1,5}$/.test(typed) && reachesInto(typed + PASSWORD_IN_URL_ENDING)) return true;
  // Most of a card number, in groups of four, as 4-6-5 or without groups: complete it with every possible check digit.
  const card = /(?<![0-9])([0-9]{4}(?:[ -][0-9]{4}){2}(?:[ -][0-9]{0,3})?|[0-9]{4}[ -][0-9]{6}[ -][0-9]{2,4}|[0-9]{12,18})$/.exec(typed)?.[1];
  if (card !== undefined) {
    const separator = /[ -]/.exec(card)?.[0] ?? "", digits = card.replace(/[ -]/g, ""), before = typed.slice(0, typed.length - card.length);
    for (let length = Math.max(15, digits.length + 1); length <= (separator ? 16 : 19); length += 1)
      for (let check = 0; check < 10; check += 1) {
        const whole = digits.padEnd(length - 1, "0") + String(check);
        const groups = length === 15 ? /^(.{4})(.{6})(.{5})$/ : /^(.{4})(.{4})(.{4})(.{4})$/;
        if (reachesInto(before + (groups.exec(whole)?.slice(1).join(separator) ?? whole))) return true;
      }
  }
  return false;
};

/**
 * Whether everything a page changed after it was read may be shown, whichever of its states the pixels caught.
 * cleared: texts found harmless by an earlier check of the same capture, kept up to date here.
 */
export const changesAreHarmless = (
  changed: NonNullable<FrameVerification["changed"]>,
  filledSecrets: ReadonlyArray<string>,
  cleared: Set<string> = new Set(),
): boolean => {
  const decision = decideFrame({ ...changed, used: 0, overflow: false }, { filledSecrets });
  if (decision.mask.length > 0 || decision.show.length !== changed.fields.length) return false;
  const runs = new Map<number | undefined, string>();
  for (const { groupId, leadingSep, text } of changed.texts) runs.set(groupId, (runs.get(groupId) ?? "") + (leadingSep ?? "") + text);
  let looked = 0;
  for (const text of [...changed.texts.map((item) => item.text), ...runs.values(), ...changed.fields.map((field) => field.value)]) {
    if (cleared.has(text)) continue;
    // The start of a filled secret, wherever it stands: a page may be typing it.
    if (filledSecrets.some((secret) => secret.length >= 4 && text.includes(secret.slice(0, 4)))) return false;
    for (const typed of secretStarts(text)) {
      if (cleared.has(typed)) continue;
      looked += typed.length;
      if (looked > MAX_SECRET_CHARS || endsInsideSecret(typed)) return false;
      cleared.add(typed);
    }
    cleared.add(text);
  }
  return true;
};
