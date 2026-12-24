// Korean writes "to X" as X로 after a vowel or ㄹ and as X으로 after any other consonant. A catalog string cannot know the
// name it gets, so it carries both forms as "(으)로"; this picks the one that fits once the name is in the sentence.
const HANGUL_START = 0xac00;
const HANGUL_END = 0xd7a3;
const RIEUL = 8;
/** Latin words in GOAT's own page names that are read with a closing consonant (Git is read 깃). */
const CLOSED_LATIN = /(?:^|[^A-Za-z])Git$/;

/** Replaces "(으)로" by the form that fits the word before it. A word whose reading is unknown keeps both forms. */
export function settleKoreanDirection(text: string): string {
  return text.replace(/\(으\)로/g, (both: string, at: number) => {
    const before = text.slice(0, at);
    const code = before.charCodeAt(before.length - 1);
    if (code >= HANGUL_START && code <= HANGUL_END) {
      const final = (code - HANGUL_START) % 28;
      return final === 0 || final === RIEUL ? "로" : "으로";
    }
    return CLOSED_LATIN.test(before) ? "으로" : both;
  });
}
