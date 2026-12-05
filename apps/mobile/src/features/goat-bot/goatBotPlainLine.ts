/**
 * Markdown reduced to plain words on one line: heading, emphasis, code, link, quote and list marks
 * go. Kept in step with web's plainLine in botChatText.ts; used for a bot's one-line preview.
 */
export function goatBotPlainLine(markdown: string): string {
  return markdown
    .replace(/```[^\n]*\n?/g, " ")
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/^\s{0,3}(#{1,6}\s+|>\s?|[-*+]\s+|\d+[.)]\s+)/gm, "")
    .replace(/\*\*|__|~~|[*`]/g, "")
    .replace(/\|/g, " ")
    .replace(/\s+/g, " ")
    .trim();
}
