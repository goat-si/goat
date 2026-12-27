import { replaceComposerContextReferences } from "@goat2/shared/composerContextReferences";

export function stripInlineContextReferences(prompt: string): string {
  return replaceComposerContextReferences(prompt, () => "");
}

