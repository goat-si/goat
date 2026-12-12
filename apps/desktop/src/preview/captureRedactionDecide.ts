// Pure host-side frame redaction decision logic shared by CaptureRedaction.ts and RecordingRedaction.ts.
import { isSensitiveField, redactText } from "@goat2/secret-redaction";
import type { CollectedFrame, CollectedText, FrameDecision } from "./captureRedactionTypes.ts";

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

  return {
    show: collected.fields
      .filter(
        (field) =>
          (field.hiddenEmpty === true && field.value === "") ||
          (field.maskedByCss !== true &&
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
            !matchesFilledSecret(field.value, options?.filledSecrets)),
      )
      .map((field) => field.index),
    mask: collected.texts.filter((text) => maskedTexts.has(text.index)).map((text) => text.index),
    maskAllText: collected.overflow,
  };
};
