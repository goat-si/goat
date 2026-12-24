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

/** Key-like endings, to see whether text that stops here would go on into a secret. */
const KEY_ENDINGS = ["A1b2C3d4E5f6G7h8I9j0K1l2M3n4P5q6R7s8T9u0", "A1B2C3D4E5F6G7H8"];

/** Whether `text` ends inside a secret: a page that types one out shows all but its end before any rule matches. */
export const endsInsideSecret = (text: string, filledSecrets?: ReadonlyArray<string>): boolean => {
  // Without the cursor such a page draws.
  const typed = text.replace(/[\s|\u2580-\u259F\u25AE]+$/, "").slice(-4_096);
  const reachesInto = (whole: string): boolean => {
    const redacted = redactText(whole);
    return redacted !== whole && !redacted.startsWith(typed);
  };
  if (KEY_ENDINGS.some((ending) => reachesInto(typed + ending))) return true;
  // A card number, ungrouped or in groups of four: complete it to 16 digits with every possible check digit.
  const card = /[0-9][0-9 -]{6,17}$/.exec(typed)?.[0];
  const digits = card?.replace(/[ -]/g, "") ?? "";
  if (card !== undefined && digits.length >= 8 && digits.length < 16) {
    const separator = /[ -]/.exec(card)?.[0] ?? "";
    const before = typed.slice(0, typed.length - card.length);
    for (let check = 0; check < 10; check += 1) {
      const whole = (digits.padEnd(15, "0") + String(check)).replace(/(.{4})(?=.)/g, `$1${separator}`);
      const redacted = redactText(before + whole);
      if (redacted !== before + whole && redacted.startsWith(before)) return true;
    }
  }
  return (filledSecrets ?? []).some((secret) => {
    for (let length = Math.min(secret.length - 1, typed.length); length >= 4; length -= 1)
      if (typed.endsWith(secret.slice(0, length))) return true;
    return false;
  });
};

/** Whether everything a page changed after it was read may be shown, whichever of its states the pixels caught. */
export const changesAreHarmless = (
  changed: NonNullable<FrameVerification["changed"]>,
  options?: { readonly filledSecrets?: ReadonlyArray<string> },
): boolean => {
  const decision = decideFrame({ ...changed, used: 0, overflow: false }, options);
  if (decision.mask.length > 0 || decision.show.length !== changed.fields.length) return false;
  const runs = new Map<number | undefined, string>();
  for (const { groupId, leadingSep, text } of changed.texts) runs.set(groupId, (runs.get(groupId) ?? "") + (leadingSep ?? "") + text);
  const shown = [...changed.texts.map((item) => item.text), ...runs.values(), ...changed.fields.map((field) => field.value)];
  return !shown.some((text) => endsInsideSecret(text, options?.filledSecrets));
};
