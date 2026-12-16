const closing = /^[,.!?…:;%)}\]”’»]/u;
const opening = /[({[“‘«]$/u;
const particle =
  /^(?:에서|으로|까지|부터|에게|한테|처럼|보다|이라고|라고|이랑|랑|은|는|이|가|을|를|에|의|로|와|과|도|만|입니다|이에요|예요|이야|야)(?=$|\s|[,.!?…:;%)}\]”’])/u;

export function joinSegments(a: string, b: string): string {
  if (
    !a ||
    !b ||
    /\s$/u.test(a) ||
    /^\s/u.test(b) ||
    closing.test(b) ||
    opening.test(a) ||
    (/[a-zA-Z0-9가-힣]$/u.test(a) && particle.test(b))
  )
    return a + b;
  return a + " " + b;
}

export function normalizeDisplay(raw: string): string {
  return raw
    .trim()
    .replace(/\s+/gu, " ")
    .replace(/ +([,.!?…:;%)}\]”’»])/gu, "$1")
    .replace(/([({[“‘«]) +/gu, "$1")
    .replace(/\S+/gu, (word) => {
      if (/^(?:\w+:\/\/|www\.)/iu.test(word)) return word;
      return word
        .replace(/([.!?])\1+/gu, "$1")
        .replace(/(?:[A-Z]\.){2,}|[.!?…](?=[A-Z가-힣])/gu, (mark) =>
          mark.length === 1 ? mark + " " : mark,
        );
    });
}

export function detectLang(text: string): "ko" | "en" | "und" {
  return /[가-힣]/u.test(text)
    ? "ko"
    : /[a-zA-Z]/u.test(text) && !/[\u3040-\u30ff\u3400-\u9fff]/u.test(text)
      ? "en"
      : "und";
}

export function paragraphBreaks(text: string): number[] {
  const limit = detectLang(text) === "ko" ? 280 : 420;
  const breaks: number[] = [];
  let last = 0,
    sentences = 0;
  for (const match of text.matchAll(/\S+[.!?…](?=\s|$)/gu)) {
    if (/^(?:(?:[A-Za-z]\.){2,}|Mr\.|Ms\.|Dr\.|e\.g\.|i\.e\.)$/u.test(match[0])) continue;
    const end = match.index + match[0].length;
    sentences++;
    if (end - last >= limit && (!last || sentences > 2)) {
      breaks.push(end);
      last = end;
      sentences = 0;
    }
  }
  return breaks;
}

// Use UTF-16 offsets from the original caption. Never round a partial unit up.
const boundary = /[\s,!?…;:%)}\]”’»]|[.](?![\da-z])/gu;
export function unitEnd(text: string, through = text.length): number {
  let end = 0;
  for (const m of text.matchAll(boundary)) {
    if (m.index >= through) break;
    if (!/^[\p{M}\u200d\ufe0f]/u.test(text.slice(m.index + 1))) end = m.index + 1;
  }
  return end;
}
export function heardPrefix(raw: string, through: number): string {
  if (through >= raw.length) return raw;
  const end = /^\s/u.test(raw.slice(through)) ? through : unitEnd(raw, through);
  return raw.slice(0, end).trimEnd();
}

export function graphemePrefix(text: string, max: number): string {
  if (text.length <= max) return text;
  if (typeof Intl === "undefined" || !Intl.Segmenter) return heardPrefix(text, max);
  const seg = new Intl.Segmenter(undefined, { granularity: "grapheme" });
  return text.slice(0, seg.segment(text).containing(max)?.index ?? 0);
}

export function tailForPill(text: string, maxChars: number): string {
  if (text.length <= maxChars) return text;
  const tail = text.slice(-Math.max(1, maxChars));
  const boundaryAt = tail.search(/\s+\S/u);
  if (/\s/u.test(text.charAt(text.length - tail.length - 1))) return tail.trimStart();
  return boundaryAt < 0 ? "" : tail.slice(boundaryAt).trimStart();
}

export function foldText(text: string): string {
  if (text.length <= 4000) return text;
  const tail = text.slice(-4000);
  const m = /[.!?…]\s+(?=\S)/u.exec(tail);
  return m ? tail.slice(m.index + m[0].length) : tailForPill(text, 4000);
}

export function keepAllForDisplay(text: string): string {
  return text.replace(/([가-힣])(?=[가-힣])/gu, "$1\u2060");
}
