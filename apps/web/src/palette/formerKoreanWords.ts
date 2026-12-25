// The Korean interface has one word for one thing: 기기 for a computer, 모바일 기기 for a phone or simulator, 새 대화 for a new
// chat. A person who learned the former words still finds every row with them.
const FORMER_WORDS: ReadonlyArray<readonly [RegExp, string]> = [
  [/새 ?(?:스레드|채팅)/gu, "새 대화"],
  [/스레드|채팅/gu, "대화"],
  [/머신/gu, "기기"],
  [/디바이스/gu, "모바일 기기"],
];

/** The query in today's words, or null when it holds none of the former ones. */
export function withCurrentKoreanWords(query: string): string | null {
  const typed = query.normalize("NFC");
  const current = FORMER_WORDS.reduce((text, [former, word]) => text.replace(former, word), typed);
  return current === typed ? null : current;
}
