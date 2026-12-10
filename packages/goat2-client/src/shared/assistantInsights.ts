// Moved from packages/v1 shared markdownPipeline.ts (Cut 2B): the plain-text test the web and the phone share before
// rendering an assistant message.
/** An assistant message that opens an Insight block keeps its single line breaks. */
export function shouldPreserveAssistantLineBreaks(text: string): boolean {
  return /^★ Insight(?:\s|─)/mu.test(text);
}
