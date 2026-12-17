// The person's lines as shown: silence phantoms that speech models invent are hidden and repetition loops are shown
// once. A module of its own so only the renderers that show user lines carry it (the web Live session chunk does not).
// Lines speech models invent over silence or room noise (video outros, subtitle credits, stage directions), compared
// without spaces or punctuation. Only a line that is nothing but one of these is dropped; ordinary short replies
// ("감사합니다", "thank you") never are.
const PHANTOM =
  /^(?:(?:지금까지)?시청(?:해)?주셔서(?:정말)?(?:감사|고맙)합?니다|구독(?:과)?좋아요(?:와)?(?:알림설정)?(?:부탁(?:드립니다|드려요|해요))?|(?:한글)?자막(?:제공|by.+)|한글자막|(?:mbc|kbs|sbs|ytn|jtbc)뉴스.*(?:입니다|기자)|다음영상에서(?:만나요|뵙겠습니다)|thank(?:s|you)forwatching|(?:please)?(?:like(?:and|&))?subscribe(?:tomychannel)?|(?:subtitles|captions|transcription|translated|translation)by.*|.*amaraorg.*|[[(]?(?:music|applause|laughter|silence|음악|박수|웃음)[\])]?|[♪♫🎵🎶]*)$/u;

/** Whether a whole user line is a known silence phantom (never true for real short replies). */
export function isSilencePhantom(text: string): boolean {
  const key = text.toLowerCase().replace(/[\s.,!?…~'"“”‘’·:;\-]/gu, "");
  return text.trim().length > 0 && PHANTOM.test(key);
}

/**
 * Collapses a phrase of one to six words said three or more times in a row (a speech model stuck in a loop) back to
 * one occurrence, and the same inside one unspaced word. A doubled word ("네 네") is speech and stays.
 */
export function collapseRepeats(text: string): string {
  return text
    .replace(/(\S{2,12}?)\1{2,}/gu, "$1")
    .replace(/(?<!\S)((?:\S+\s+){0,5}?\S+)(?:\s+\1){2,}(?=[\s.,!?…]|$)/gu, "$1");
}
