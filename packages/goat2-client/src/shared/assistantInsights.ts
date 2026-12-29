/** An assistant message that opens an Insight block keeps its single line breaks. */
export function shouldPreserveAssistantLineBreaks(text: string): boolean {
  return /^★ Insight(?:\s|─)/mu.test(text);
}
