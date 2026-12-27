import { replaceComposerContextReferences } from "./composerContext/composerContextReferences.ts";

export function stripInlineContextReferences(prompt: string): string {
  return replaceComposerContextReferences(prompt, () => "");
}
