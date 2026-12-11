// Seam (lane P3-D): replaces v1 apps/web/src/speech/useCommentSpeech.tsx @916b5ccc1b2. GOAT 2 has no voice
// transcription yet, so a review comment has no voice controls: the hook reports nothing to show and never blocks
// sending (v1 returns visible: false the same way when no speech grant exists). Listed in docs/PROVENANCE.md.
import type { EnvironmentId } from "@goat2/contracts";
import type { ReactNode, RefObject } from "react";
import { thisMachineEn } from "../../../i18n/machine.ts";

const voice = {
  blocksSubmission: () => false,
  cancel: () => {},
};

export function useCommentSpeech(_input: {
  environmentId: EnvironmentId;
  textareaRef: RefObject<HTMLTextAreaElement | null>;
  text: string;
  onTextChange: (text: string) => void;
  disabled?: boolean;
}) {
  return { voice, visible: false, destinationLabel: thisMachineEn() };
}

export function CommentSpeechControls(_props: { speech: ReturnType<typeof useCommentSpeech> }) {
  return null;
}

export function CommentSpeechScope({
  children,
  ...input
}: Parameters<typeof useCommentSpeech>[0] & {
  children: (speech: ReturnType<typeof useCommentSpeech>) => ReactNode;
}) {
  return children(useCommentSpeech(input));
}
