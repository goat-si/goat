// Review comments have no voice controls, so speech never blocks submission.
import type { EnvironmentId } from "@goat2/contracts";
import type { ReactNode, RefObject } from "react";
import { thisMachineEn } from "../i18n/machine.ts";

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
