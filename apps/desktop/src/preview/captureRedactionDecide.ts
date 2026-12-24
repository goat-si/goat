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
    }) &&
    redactText(field.value) === field.value &&
    !matchesFilledSecret(field.value, options?.filledSecrets);
  const isHiddenEmpty = (field: CollectedField): boolean => field.hiddenEmpty === true && field.value === "";
  const plain = collected.fields.filter((field) => isHiddenEmpty(field) && isPlain(field)).map((field) => field.index);

  return {
    show: collected.fields.filter((field) => isHiddenEmpty(field) || isPlain(field)).map((field) => field.index),
    mask: collected.texts.filter((text) => maskedTexts.has(text.index)).map((text) => text.index),
    maskAllText: collected.overflow,
    ...(plain.length > 0 ? { plain } : {}),
  };
};

const KEY = "A1b2C3d4E5f6G7h8I9j0K1l2M3n4P5q6R7s8T9u0";
/** Ways a secret could go on, to see whether text that stops here would become one: characters, then what ends its rule. */
const SECRET_ENDINGS = [KEY, "A1B2C3D4E5F6G7H8", ...["@h.co", '"', "'", "." + KEY].map((end) => KEY + end), "." + KEY, "." + KEY + "." + KEY];
/** Text looked at before the place a secret may stop. */
const SECRET_WINDOW = 512;
/** The most places looked at in one frame. Past it the change is not judged. */
const MAX_SECRET_STOPS = 4_000;
const PUNCTUATION = /[\s|.,;:!?)\]}>"'\u2026\u2580-\u259F\u25AE]+$/;

/** Where a secret could stop: the end, and each word that is not plain prose, with and without its punctuation. */
const secretStops = (text: string): ReadonlySet<number> => {
  const stops = new Set([text.length, text.replace(PUNCTUATION, "").length]);
  let before = "";
  for (const { 0: word, index } of text.matchAll(/\S+/g)) {
    // Only a filter for speed: a secret mixes letters with digits, separators or case, is a long number or one in groups of
    // four, or follows a name for a secret.
    if (
      /[_\-:=@]|[A-Za-z][0-9]|[0-9][A-Za-z]|[a-z][A-Z]|[A-Z]{4}|[0-9]{12}/.test(word) ||
      /^(?:bearer|basic|--?.*|.*[:=]["']?)$/i.test(before) || (/^[0-9]/.test(word) && /^[0-9]{4}$/.test(before))
    ) {
      stops.add(index + word.length);
      stops.add(index + word.replace(PUNCTUATION, "").length);
    }
    before = word;
  }
  stops.delete(0);
  return stops;
};

/** Whether `typed` ends inside a secret: a page that types one out shows most of it before any rule matches. */
const endsInsideSecret = (typed: string, secrets: ReadonlyArray<string>): boolean => {
  const reachesInto = (whole: string, kept: string): boolean => {
    const redacted = redactText(whole);
    return redacted !== whole && !redacted.startsWith(kept);
  };
  if (SECRET_ENDINGS.some((ending) => reachesInto(typed + ending, typed))) return true;
  // A card number in its groups, or most of one without: complete it with every possible check digit.
  const card = /(?:^|[^0-9-])([0-9]{4}(?:[ -][0-9]{4})+(?:[ -][0-9]{0,3})?|[0-9]{12,15})$/.exec(typed)?.[1];
  if (card !== undefined) {
    const separator = /[ -]/.exec(card)?.[0] ?? "";
    const digits = card.replace(/[ -]/g, "").padEnd(15, "0"), before = typed.slice(0, typed.length - card.length);
    for (let check = 0; check < 10; check += 1)
      if (reachesInto(before + (digits + String(check)).replace(/(.{4})(?=.)/g, `$1${separator}`), typed)) return true;
  }
  return secrets.some((secret) => {
    for (let length = Math.min(secret.length - 1, typed.length); length >= 4; length -= 1)
      if (typed.endsWith(secret.slice(0, length))) return true;
    return false;
  });
};

/** What a frame keeps masked that no rule would find again by itself: a page may show it elsewhere as plain text. */
export const maskedValues = (collected: CollectedFrame, decision: FrameDecision): ReadonlyArray<string> => {
  const show = new Set(decision.show);
  return [
    ...collected.fields.filter((field) => !show.has(field.index)).map((field) => field.value),
    ...collected.texts.filter((text) => text.maskedByCss === true).map((text) => text.text.trim()),
  ].filter((value) => value.length >= 4);
};

/** Whether everything a page changed after it was read may be shown, whichever of its states the pixels caught. */
export const changesAreHarmless = (changed: NonNullable<FrameVerification["changed"]>, secrets: ReadonlyArray<string>): boolean => {
  const decision = decideFrame({ ...changed, used: 0, overflow: false }, { filledSecrets: secrets });
  if (decision.mask.length > 0 || decision.show.length !== changed.fields.length) return false;
  const runs = new Map<number | undefined, string>();
  for (const { groupId, leadingSep, text } of changed.texts) runs.set(groupId, (runs.get(groupId) ?? "") + (leadingSep ?? "") + text);
  const windows = new Set<string>();
  for (const text of new Set([...changed.texts.map((item) => item.text), ...runs.values(), ...changed.fields.map((field) => field.value)]))
    for (const stop of secretStops(text)) windows.add(text.slice(Math.max(0, stop - SECRET_WINDOW), stop));
  return windows.size <= MAX_SECRET_STOPS && ![...windows].some((typed) => endsInsideSecret(typed, secrets));
};
