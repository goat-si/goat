import { settlePromise, squashAtomCommandFailure } from "@goat2/client-runtime/state/runtime";
import { AsyncResult } from "effect/reactivity";
import * as Dialog from "../../components/ui/Dialog";
import { TextInputWrapper } from "expo-paste-input";
import { CustomAnswerInput } from "./CustomAnswerInput";
import { useNativePaste } from "../../lib/useNativePaste";
import { convertPastedImagesToAttachments } from "../../lib/composerImages";
import { PROVIDER_SEND_TURN_MAX_ATTACHMENTS, type UserInputQuestion } from "@goat2/contracts";
import { useAtomValue } from "@effect/atom-react";
import { View } from "react-native";
import { useEffect, useEffectEvent, useRef, useState } from "react";
import { ComposerAttachmentButton } from "./ComposerAttachmentButton";
import { ComposerAttachmentStrip } from "../../components/ComposerAttachmentStrip";
import {
  captureComposerPhoto,
  pickComposerFiles,
  pickComposerMedia,
} from "../../lib/composerImages";
import { useSafeGT } from "../../i18n/safeGT";
import { showComposerCameraRefusal } from "./composerCameraRefusal";
import { useThreadSelection } from "../../state/use-thread-selection";
import { useNavigation } from "@react-navigation/native";
import { FilePreviewModal, type FilePreviewSource } from "../../components/FilePreviewModal";
import { VideoPreviewModal, type VideoPreviewSource } from "../../components/VideoPreviewModal";
import { useServerConfigs } from "../../state/entities";
import { appAtomRegistry } from "../../state/atom-registry";
import {
  appendComposerDraftAttachments,
  composerDraftsAtom,
  removeComposerDraftAttachment,
  releaseUnusedComposerAttachmentFiles,
} from "../../state/use-composer-drafts";
import {
  changeQuestionAttachmentPreparation,
  questionAttachmentDraftKey,
  questionAttachmentPreparationAtom,
} from "../../state/question-attachments";

export function QuestionAttachments(props: {
  requestId: string;
  question: UserInputQuestion;
  questions: ReadonlyArray<UserInputQuestion>;
  disabled: boolean;
  value: string;
  onChangeText: (value: string) => void;
  onInputFocusChange?: ((focused: boolean) => void) | undefined;
}) {
  const gt = useSafeGT();
  const { selectedThread } = useThreadSelection();
  const navigation = useNavigation();
  const [previewFile, setPreviewFile] = useState<FilePreviewSource | null>(null);
  const [previewVideo, setPreviewVideo] = useState<VideoPreviewSource | null>(null);
  const configs = useServerConfigs();
  const drafts = useAtomValue(composerDraftsAtom);
  const scopeKey = JSON.stringify([
    selectedThread?.environmentId,
    selectedThread?.id,
    props.requestId,
    props.question.id,
  ]);
  // Unmounted inputs never emit onBlur; explicitly release keyboard ownership.
  const focusedRef = useRef(false);
  const onInputFocusChange = props.onInputFocusChange;
  const releaseFocus = useEffectEvent(() => {
    if (focusedRef.current) onInputFocusChange?.(false);
  });
  useEffect(() => () => releaseFocus(), []);
  const pickerScope = useRef<{ key: string; active: boolean } | null>(null);
  useEffect(() => {
    const scope = { key: scopeKey, active: true };
    pickerScope.current = scope;
    return () => {
      scope.active = false;
    };
  }, [scopeKey]);
  /** Attachments on this request's other questions, which share the message's attachment limit. */
  const otherQuestionsAttachmentCount = (key: string) => {
    if (!selectedThread) return 0;
    const current = appAtomRegistry.get(composerDraftsAtom);
    return props.questions.reduce((count, question) => {
      const target = questionAttachmentDraftKey(
        selectedThread.environmentId,
        selectedThread.id,
        props.requestId,
        question.id,
      );
      return target === key ? count : count + (current[target]?.attachments.length ?? 0);
    }, 0);
  };
  const append = (
    key: string,
    attachments: Parameters<typeof appendComposerDraftAttachments>[1],
  ) => {
    if (!selectedThread) return 0;
    const otherCount = otherQuestionsAttachmentCount(key);
    return appendComposerDraftAttachments(key, attachments, {
      maxAttachments: Math.max(0, PROVIDER_SEND_TURN_MAX_ATTACHMENTS - otherCount),
    });
  };
  const paste = useNativePaste((uris) => {
    const scope = pickerScope.current;
    if (
      !selectedThread ||
      props.disabled ||
      !configs.get(selectedThread.environmentId)?.environment.capabilities.questionAttachments
    )
      return;
    const key = questionAttachmentDraftKey(
      selectedThread.environmentId,
      selectedThread.id,
      props.requestId,
      props.question.id,
    );
    changeQuestionAttachmentPreparation(key, 1);
    void convertPastedImagesToAttachments({ uris })
      .then(async (result) => {
        if (
          scope?.active &&
          (appAtomRegistry.get(questionAttachmentPreparationAtom)[key] ?? 0) > 0
        ) {
          const problems = [
            ...(result.error ? [result.error] : []),
            ...(append(key, result.attachments) > 0 ? ["Too many attachments."] : []),
          ];
          if (problems.length) Dialog.alert("Could not paste image", problems.join("\n\n"));
        } else await releaseUnusedComposerAttachmentFiles(result.attachments);
      })
      .catch((error) =>
        Dialog.alert(
          "Could not paste image",
          error instanceof Error ? error.message : "Try again.",
        ),
      )
      .finally(() => changeQuestionAttachmentPreparation(key, -1));
  });
  if (!selectedThread || props.question.allowCustomAnswer === false) return null;
  const { environmentId, id: threadId } = selectedThread;
  const capabilities = configs.get(environmentId)?.environment.capabilities;
  const canAttach = capabilities?.questionAttachments === true;
  const key = questionAttachmentDraftKey(
    environmentId,
    threadId,
    props.requestId,
    props.question.id,
  );
  const attachments = drafts[key]?.attachments ?? [];
  const pick = async (kind: "media" | "files" | "camera") => {
    const scope = pickerScope.current;
    changeQuestionAttachmentPreparation(key, 1);
    const picked = await settlePromise(async () => {
      const existingCount = appAtomRegistry.get(composerDraftsAtom)[key]?.attachments.length ?? 0;
      // The camera counts every question's attachments, as append's shared limit will.
      const captured =
        kind === "camera"
          ? await captureComposerPhoto({
              existingCount: existingCount + otherQuestionsAttachmentCount(key),
            })
          : null;
      const result =
        captured ??
        (kind === "files"
          ? await pickComposerFiles({
              existingCount,
              maxBytes: capabilities?.fileAttachments?.maxUploadBytes,
            })
          : await pickComposerMedia({
              existingCount,
              maxVideoBytes: capabilities?.fileAttachments?.maxUploadBytes,
            }));
      const picked = "files" in result ? result.files : result.attachments;
      // Resolution on another client clears the reservation while the picker is open.
      if (
        !scope?.active ||
        (appAtomRegistry.get(questionAttachmentPreparationAtom)[key] ?? 0) === 0
      ) {
        await releaseUnusedComposerAttachmentFiles(picked);
        return;
      }
      if (captured?.refusal) {
        showComposerCameraRefusal(gt, captured.refusal);
      }
      const rejected = append(key, picked);
      if (result.error || rejected > 0)
        Dialog.alert(
          kind === "camera" ? gt("Could not take photo") : "Could not attach file",
          result.error ?? "Too many attachments.",
        );
    });
    changeQuestionAttachmentPreparation(key, -1);
    if (AsyncResult.isFailure(picked)) {
      const error = squashAtomCommandFailure(picked);
      Dialog.alert("Could not attach file", error instanceof Error ? error.message : "Try again.");
    }
  };
  return (
    <View className="gap-2">
      {canAttach ? (
        <ComposerAttachmentButton
          disabled={props.disabled}
          supportsFiles={Boolean(capabilities?.fileAttachments)}
          onPickMedia={() => pick("media")}
          onPickFiles={() => pick("files")}
          onTakePhoto={() => pick("camera")}
        />
      ) : null}
      <ComposerAttachmentStrip
        environmentId={environmentId}
        attachments={attachments}
        onRemove={(id) => {
          if (!props.disabled) removeComposerDraftAttachment(key, id);
        }}
        onPressPreview={setPreviewFile}
        onPressVideo={(attachment, sourceIdentifier) =>
          setPreviewVideo({ type: "local", attachment, sourceIdentifier })
        }
        onPressDocument={(attachment) =>
          navigation.navigate("ThreadAttachment", {
            environmentId: String(environmentId),
            threadId: String(threadId),
            attachmentId: attachment.id,
            name: attachment.name,
            mimeType: attachment.mimeType,
            sizeBytes: String(attachment.sizeBytes),
            draftKey: key,
          })
        }
      />
      <FilePreviewModal source={previewFile} onRequestClose={() => setPreviewFile(null)} />
      <VideoPreviewModal source={previewVideo} onRequestClose={() => setPreviewVideo(null)} />
      <TextInputWrapper onPaste={paste}>
        <CustomAnswerInput
          value={props.value}
          multiline={props.question.initialAnswer !== undefined}
          disabled={props.disabled}
          onChangeText={props.onChangeText}
          onFocus={() => {
            focusedRef.current = true;
            onInputFocusChange?.(true);
          }}
          onBlur={() => {
            focusedRef.current = false;
            onInputFocusChange?.(false);
          }}
        />
      </TextInputWrapper>
    </View>
  );
}
