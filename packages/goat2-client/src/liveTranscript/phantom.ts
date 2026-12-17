// The person's lines as shown: silence phantoms that speech models invent are hidden and repetition loops are shown
// once. A module of its own so only the renderers that show user lines carry it (the web Live session chunk does not).
// Both apply to recognized speech only, never to typed lines or GOAT's replies.

// Lines speech models invent over silence or room noise (video outros, subtitle credits, bracketed stage directions),
// compared without spaces or punctuation. Only a line that is nothing but one of these is dropped; ordinary short
// replies ("감사합니다", "thank you", "음악") and sentences that merely mention them never are.
const PHANTOM =
  /^(?:(?:지금까지)?시청(?:해)?주셔서(?:정말)?(?:감사|고맙)합?니다|구독(?:과)?좋아요(?:와)?(?:알림설정)?(?:부탁(?:드립니다|드려요|해요))?|(?:한글)?자막(?:제공|by[a-z가-힣]{2,24})|(?:mbc|kbs|sbs|ytn|jtbc)뉴스[가-힣]{3}(?:기자)?입니다|다음영상에서(?:만나요|뵙겠습니다)|thank(?:s|you)forwatching|(?:please)?(?:like(?:and|&))?subscribe(?:tomychannel)?|(?:subtitles|captions|transcription|translated|translation)by(?:the)?(?:amaraorg)?(?:community)?|(?:the)?amaraorg(?:community)?|[[(](?:music|applause|laughter|silence|음악|박수|웃음)[\])]|[♪♫🎵🎶]+)$/u;

/** Whether a whole recognized user line is a known silence phantom (never true for real short replies). */
export function isSilencePhantom(text: string): boolean {
  const key = text.toLowerCase().replace(/[\s.,!?…~'"“”‘’·:;\-]/gu, "");
  return key.length > 0 && PHANTOM.test(key);
}

/** Keeps a repeated unit that holds a digit of any script ("7", "７", "٧"): amounts and identifiers repeat on purpose. */
const once = (match: string, unit: string) => (/\p{Nd}/u.test(unit) ? match : unit);

/**
 * Collapses a phrase of one to six words said three or more times in a row (a speech model stuck in a loop) back to
 * one occurrence, and a Hangul unit of three or more syllables repeated inside one unspaced word. A doubled word
 * ("네 네"), emphasis ("그래그래그래") and anything with digits ("1000000", "123123123") stay as they are.
 */
export function collapseRepeats(text: string): string {
  return text
    .replace(/([가-힣]{3,12}?)\1{2,}/gu, once)
    .replace(/(?<!\S)((?:\S+\s+){0,5}?\S+)(?:\s+\1){2,}(?=[\s.,!?…]|$)/gu, once);
}
