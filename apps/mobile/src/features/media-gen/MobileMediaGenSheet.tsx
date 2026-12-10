import { useEffect, useRef, useState } from "react";
import {
  ActivityIndicator,
  Modal,
  Pressable,
  ScrollView,
  TextInput,
  View,
} from "react-native";
import type { Goat2PenConnectionTarget } from "@goat/client-runtime/connection";
import {
  defaultMediaModel,
  filterMediaModels,
  validateMediaImageRequest,
  validateMediaVideoRequest,
  type MediaGenerationResult,
  type MediaOperation,
  type MediaProviderChoice,
  type MediaVideoKeyframe,
} from "@goat2/client";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { useEnvironments } from "../../state/environments";
import { isGoat2PenTarget } from "../settings/SettingsRouteScreen.logic";
import {
  editMobileImage,
  generateMobileImage,
  generateMobileVideo,
} from "./api";
import { useMobileMediaCapabilities } from "./capabilitiesStore";
import {
  closeMobileMediaGenStudio,
  useMobileMediaGenStudioRequest,
  type MobileMediaGenStudioRequest,
} from "./events";
import { MobileMediaGenCard } from "./MobileMediaGenCard";

function newMediaClientRequestId(): string {
  return `mg-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

function toProviderChoice(provider: string | undefined): MediaProviderChoice | undefined {
  if (provider === "openai" || provider === "google" || provider === "xai") return provider;
  return undefined;
}

export function MobileMediaGenSheetHost() {
  const request = useMobileMediaGenStudioRequest();
  if (!request) return null;
  return <MobileMediaGenSheet key={request.nonce} request={request} />;
}

export function MobileMediaGenSheet({
  request,
}: {
  readonly request: MobileMediaGenStudioRequest;
}) {
  const gt = useSafeGT();
  const { environments } = useEnvironments();
  const env = environments.find((e) => e.environmentId === request.environmentId);
  const penTarget =
    env && isGoat2PenTarget(env) ? (env.entry.target as Goat2PenConnectionTarget) : null;

  const capsState = useMobileMediaCapabilities(penTarget ? request.environmentId : null, penTarget);
  const capabilities = capsState.data;
  const loadingCaps = capsState.status === "loading";
  const [operation, setOperation] = useState<MediaOperation>(request.operation);
  const [prompt, setPrompt] = useState(request.prompt ?? "");
  const [selectedModelId, setSelectedModelId] = useState(request.model ?? "");
  const [aspectRatio, setAspectRatio] = useState(request.aspectRatio ?? "");
  const [resolution, setResolution] = useState(request.resolution ?? "");
  const [durationSeconds, setDurationSeconds] = useState(6);
  const [transparentBg, setTransparentBg] = useState(false);
  const [includeAudio, setIncludeAudio] = useState(true);
  const [refDraft, setRefDraft] = useState("");
  const [references, setReferences] = useState<ReadonlyArray<string>>(
    request.referenceImage ? [request.referenceImage] : [],
  );
  const [firstFramePath, setFirstFramePath] = useState("");
  const [lastFramePath, setLastFramePath] = useState("");
  const [kfPathDraft, setKfPathDraft] = useState("");
  const [kfTimeDraft, setKfTimeDraft] = useState("2");
  const [keyframes, setKeyframes] = useState<ReadonlyArray<MediaVideoKeyframe>>([]);
  const activeRequest = useRef<AbortController | null>(null);
  useEffect(() => () => {
    activeRequest.current?.abort();
    activeRequest.current = null;
  }, []);
  const [submitting, setSubmitting] = useState(false);
  const [errorText, setErrorText] = useState<string | null>(null);
  const [latestResult, setLatestResult] = useState<MediaGenerationResult | null>(null);
  const effectiveError = errorText ?? capsState.error;

  const models = filterMediaModels(capabilities, operation);
  const activeModel =
    models.find((m) => m.modelId === selectedModelId) ?? defaultMediaModel(capabilities, operation);
  const isVideo = operation === "generate_video";
  const isEdit = operation === "edit_image";

  function handleAddReference() {
    const trimmed = refDraft.trim();
    if (!trimmed) return;
    setReferences((prev) => (prev.includes(trimmed) ? prev : [...prev, trimmed]));
    setRefDraft("");
  }

  function handleAddKeyframe() {
    const trimmed = kfPathDraft.trim();
    const sec = Number.parseFloat(kfTimeDraft);
    if (!trimmed || !Number.isFinite(sec) || sec < 0) return;
    setKeyframes((prev) => [...prev, { imagePath: trimmed, timestampSeconds: sec }]);
    setKfPathDraft("");
  }

  async function handleGenerate() {
    if (!penTarget) {
      setErrorText(gt("Connect to a host to generate media."));
      return;
    }
    setErrorText(null);
    const trimmedPrompt = prompt.trim();
    const provider = toProviderChoice(activeModel?.provider);
    const model = activeModel?.modelId;

    if (isVideo) {
      const args = {
        prompt: trimmedPrompt,
        ...(provider ? { provider } : {}),
        ...(model ? { model } : {}),
        ...(firstFramePath.trim() ? { imagePath: firstFramePath.trim() } : {}),
        ...(lastFramePath.trim() ? { lastFramePath: lastFramePath.trim() } : {}),
        ...(keyframes.length > 0 ? { keyframes: [...keyframes] } : {}),
        ...(references.length > 0 ? { referenceImages: [...references] } : {}),
        durationSeconds,
        ...(aspectRatio ? { aspectRatio } : {}),
        ...(resolution ? { resolution } : {}),
        audio: includeAudio,
        clientRequestId: newMediaClientRequestId(),
      };
      const issues = validateMediaVideoRequest(args, activeModel);
      if (issues.length > 0) {
        setErrorText(issues[0]?.message ?? gt("Generation failed"));
        return;
      }
      activeRequest.current?.abort();
      const controller = new AbortController();
      activeRequest.current = controller;
      setSubmitting(true);
      try {
        const res = await generateMobileVideo(penTarget, request.threadId, args, undefined, controller.signal);
        if (!controller.signal.aborted) setLatestResult(res);
      } catch (err: unknown) {
        if (!controller.signal.aborted && !(err instanceof Error && err.name === "AbortError")) {
          setErrorText(err instanceof Error ? err.message : gt("Generation failed"));
        }
      }
      if (activeRequest.current === controller) {
        activeRequest.current = null;
        setSubmitting(false);
      }
      return;
    }

    const args = {
      prompt: trimmedPrompt,
      ...(provider ? { provider } : {}),
      ...(model ? { model } : {}),
      ...(references.length > 0 ? { referenceImages: [...references] } : {}),
      ...(aspectRatio ? { aspectRatio } : {}),
      ...(resolution ? { resolution } : {}),
      ...(transparentBg ? { transparentBackground: true } : {}),
      clientRequestId: newMediaClientRequestId(),
    };
    const issues = validateMediaImageRequest(args, activeModel);
    if (issues.length > 0) {
      setErrorText(issues[0]?.message ?? gt("Generation failed"));
      return;
    }
    activeRequest.current?.abort();
    const controller = new AbortController();
    activeRequest.current = controller;
    setSubmitting(true);
    const generate = isEdit ? editMobileImage : generateMobileImage;
    try {
      const res = await generate(penTarget, request.threadId, args, undefined, controller.signal);
      if (!controller.signal.aborted) setLatestResult(res);
    } catch (err: unknown) {
      if (!controller.signal.aborted && !(err instanceof Error && err.name === "AbortError")) {
        setErrorText(err instanceof Error ? err.message : gt("Generation failed"));
      }
    }
    if (activeRequest.current === controller) {
      activeRequest.current = null;
      setSubmitting(false);
    }
  }

  return (
    <Modal
      visible
      animationType="slide"
      presentationStyle="pageSheet"
      onRequestClose={closeMobileMediaGenStudio}
    >
      <View className="flex-1 bg-screen">
        <View className="flex-row items-center justify-between border-b border-border-subtle px-4 py-3">
          <Text className="font-goat-bold text-base text-foreground">{gt("Media Studio")}</Text>
          <Pressable
            accessibilityRole="button"
            onPress={closeMobileMediaGenStudio}
            className="rounded-lg border border-border bg-card-alt px-3 py-1.5 active:opacity-70"
          >
            <Text className="font-sans text-xs text-foreground">{gt("Close")}</Text>
          </Pressable>
        </View>

        <ScrollView className="flex-1 px-4 py-3" contentContainerClassName="gap-3 pb-8">
          <View className="flex-row rounded-xl border border-border bg-card-alt p-1">
            {(
              [
                ["generate_image", gt("Image")],
                ["edit_image", gt("Edit")],
                ["generate_video", gt("Video")],
              ] as const
            ).map(([op, label]) => (
              <Pressable
                key={op}
                accessibilityRole="tab"
                accessibilityState={{ selected: operation === op }}
                onPress={() => {
                  setOperation(op);
                  setSelectedModelId("");
                  setErrorText(null);
                }}
                className={
                  operation === op
                    ? "flex-1 items-center rounded-lg bg-card py-2"
                    : "flex-1 items-center rounded-lg py-2"
                }
              >
                <Text
                  className={
                    operation === op
                      ? "font-goat-semibold text-xs text-foreground"
                      : "font-sans text-xs text-foreground-muted"
                  }
                >
                  {label}
                </Text>
              </Pressable>
            ))}
          </View>

          {loadingCaps ? (
            <View className="py-4 items-center">
              <ActivityIndicator size="small" />
            </View>
          ) : null}

          {!penTarget ? (
            <View className="rounded-xl border border-border bg-card-alt p-3">
              <Text className="font-sans text-xs text-foreground-muted">
                {gt("Connect to a host to generate media.")}
              </Text>
            </View>
          ) : null}

          {models.length > 0 ? (
            <View className="gap-1.5">
              <Text className="font-sans text-xs text-foreground-muted">{gt("Model")}</Text>
              <View className="flex-row flex-wrap gap-1.5">
                {models.map((m) => {
                  const selected = activeModel?.modelId === m.modelId;
                  return (
                    <Pressable
                      key={m.modelId}
                      accessibilityRole="button"
                      onPress={() => setSelectedModelId(m.modelId)}
                      className={
                        selected
                          ? "rounded-lg border border-primary bg-primary px-2.5 py-1.5"
                          : "rounded-lg border border-border bg-card-alt px-2.5 py-1.5"
                      }
                    >
                      <Text
                        className={
                          selected
                            ? "font-goat-semibold text-xs text-primary-foreground"
                            : "font-sans text-xs text-foreground"
                        }
                      >
                        {m.displayName}
                      </Text>
                    </Pressable>
                  );
                })}
              </View>
            </View>
          ) : null}

          {activeModel && !activeModel.configured && activeModel.requiredSecretName ? (
            <View className="rounded-xl border border-border bg-card-alt p-2.5">
              <Text className="font-sans text-xs text-foreground-muted">
                {gt("Add {secret} in Settings > Secrets to enable {model}.", {
                  secret: activeModel.requiredSecretName,
                  model: activeModel.displayName,
                })}
              </Text>
            </View>
          ) : null}

          <View className="gap-1.5">
            <Text className="font-sans text-xs text-foreground-muted">{gt("Prompt")}</Text>
            <TextInput
              multiline
              numberOfLines={3}
              value={prompt}
              onChangeText={setPrompt}
              placeholder={
                isVideo
                  ? gt("Describe the shot, motion, and lighting…")
                  : isEdit
                    ? gt("Describe the edit to apply…")
                    : gt("Describe the image to generate…")
              }
              className="min-h-[84px] rounded-xl border border-border bg-card px-3 py-2.5 font-sans text-sm text-foreground"
              textAlignVertical="top"
            />
          </View>

          {activeModel && activeModel.aspectRatios.length > 0 ? (
            <View className="gap-1.5">
              <Text className="font-sans text-xs text-foreground-muted">{gt("Aspect ratio")}</Text>
              <View className="flex-row flex-wrap gap-1.5">
                {activeModel.aspectRatios.map((ar) => (
                  <Pressable
                    key={ar}
                    onPress={() => setAspectRatio((prev) => (prev === ar ? "" : ar))}
                    className={
                      aspectRatio === ar
                        ? "rounded-lg border border-primary bg-primary px-2.5 py-1"
                        : "rounded-lg border border-border bg-card-alt px-2.5 py-1"
                    }
                  >
                    <Text
                      className={
                        aspectRatio === ar
                          ? "font-mono text-xs text-primary-foreground"
                          : "font-mono text-xs text-foreground"
                      }
                    >
                      {ar}
                    </Text>
                  </Pressable>
                ))}
              </View>
            </View>
          ) : null}

          {isVideo && activeModel && activeModel.durationsSeconds.length > 0 ? (
            <View className="gap-1.5">
              <Text className="font-sans text-xs text-foreground-muted">{gt("Duration")}</Text>
              <View className="flex-row flex-wrap gap-1.5">
                {activeModel.durationsSeconds.map((sec) => (
                  <Pressable
                    key={sec}
                    onPress={() => setDurationSeconds(sec)}
                    className={
                      durationSeconds === sec
                        ? "rounded-lg border border-primary bg-primary px-2.5 py-1"
                        : "rounded-lg border border-border bg-card-alt px-2.5 py-1"
                    }
                  >
                    <Text
                      className={
                        durationSeconds === sec
                          ? "font-mono text-xs text-primary-foreground"
                          : "font-mono text-xs text-foreground"
                      }
                    >
                      {sec}s
                    </Text>
                  </Pressable>
                ))}
              </View>
            </View>
          ) : null}

          <View className="flex-row flex-wrap gap-2">
            {!isVideo && activeModel?.supportsTransparentBackground ? (
              <Pressable
                onPress={() => setTransparentBg((prev) => !prev)}
                className={
                  transparentBg
                    ? "rounded-lg border border-primary bg-primary px-3 py-1.5"
                    : "rounded-lg border border-border bg-card-alt px-3 py-1.5"
                }
              >
                <Text
                  className={
                    transparentBg
                      ? "font-sans text-xs text-primary-foreground"
                      : "font-sans text-xs text-foreground"
                  }
                >
                  {gt("Transparent background")}
                </Text>
              </Pressable>
            ) : null}
            {isVideo && activeModel?.supportsAudio ? (
              <Pressable
                onPress={() => setIncludeAudio((prev) => !prev)}
                className={
                  includeAudio
                    ? "rounded-lg border border-primary bg-primary px-3 py-1.5"
                    : "rounded-lg border border-border bg-card-alt px-3 py-1.5"
                }
              >
                <Text
                  className={
                    includeAudio
                      ? "font-sans text-xs text-primary-foreground"
                      : "font-sans text-xs text-foreground"
                  }
                >
                  {gt("Include audio")}
                </Text>
              </Pressable>
            ) : null}
          </View>

          <View className="gap-1.5">
            <Text className="font-sans text-xs text-foreground-muted">{gt("Reference images")}</Text>
            <View className="flex-row gap-2">
              <TextInput
                value={refDraft}
                onChangeText={setRefDraft}
                placeholder={gt("Path to reference image")}
                className="flex-1 rounded-xl border border-border bg-card px-3 py-2 font-mono text-xs text-foreground"
              />
              <Pressable
                onPress={handleAddReference}
                className="justify-center rounded-xl border border-border bg-card-alt px-3 py-2 active:opacity-70"
              >
                <Text className="font-sans text-xs text-foreground">{gt("Add")}</Text>
              </Pressable>
            </View>
            {references.length > 0 ? (
              <View className="flex-row flex-wrap gap-1.5">
                {references.map((refPath) => (
                  <Pressable
                    key={refPath}
                    onPress={() => setReferences((prev) => prev.filter((p) => p !== refPath))}
                    className="rounded-lg border border-border bg-card-alt px-2 py-1"
                  >
                    <Text className="font-mono text-xs text-foreground">{refPath} ×</Text>
                  </Pressable>
                ))}
              </View>
            ) : null}
          </View>

          {isVideo ? (
            <View className="gap-2 rounded-xl border border-border bg-card-alt p-3">
              <TextInput
                value={firstFramePath}
                onChangeText={setFirstFramePath}
                placeholder={gt("First frame")}
                className="rounded-lg border border-border bg-card px-3 py-2 font-mono text-xs text-foreground"
              />
              <TextInput
                value={lastFramePath}
                onChangeText={setLastFramePath}
                placeholder={gt("Last frame")}
                className="rounded-lg border border-border bg-card px-3 py-2 font-mono text-xs text-foreground"
              />
              {activeModel && activeModel.maxKeyframes > 0 ? (
                <View className="gap-1.5">
                  <Text className="font-sans text-xs text-foreground-muted">{gt("Keyframes")}</Text>
                  <View className="flex-row gap-2">
                    <TextInput
                      value={kfPathDraft}
                      onChangeText={setKfPathDraft}
                      placeholder={gt("Keyframe image path")}
                      className="flex-1 rounded-lg border border-border bg-card px-2.5 py-1.5 font-mono text-xs text-foreground"
                    />
                    <TextInput
                      value={kfTimeDraft}
                      onChangeText={setKfTimeDraft}
                      keyboardType="decimal-pad"
                      placeholder={gt("Sec")}
                      className="w-16 rounded-lg border border-border bg-card px-2.5 py-1.5 font-mono text-xs text-foreground"
                    />
                    <Pressable
                      onPress={handleAddKeyframe}
                      className="justify-center rounded-lg border border-border bg-card px-2.5 py-1.5"
                    >
                      <Text className="font-sans text-xs text-foreground">{gt("Add")}</Text>
                    </Pressable>
                  </View>
                  {keyframes.length > 0 ? (
                    <View className="flex-row flex-wrap gap-1.5">
                      {keyframes.map((kf, idx) => (
                        <Pressable
                          key={`${kf.imagePath}:${kf.timestampSeconds}:${idx}`}
                          onPress={() => setKeyframes((prev) => prev.filter((_, i) => i !== idx))}
                          className="rounded-lg border border-border bg-card px-2 py-1"
                        >
                          <Text className="font-mono text-xs text-foreground">
                            @{kf.timestampSeconds}s {kf.imagePath} ×
                          </Text>
                        </Pressable>
                      ))}
                    </View>
                  ) : null}
                </View>
              ) : null}
            </View>
          ) : null}

          {effectiveError ? (
            <Text className="font-sans text-xs text-danger-foreground">{effectiveError}</Text>
          ) : null}

          <Pressable
            accessibilityRole="button"
            disabled={submitting}
            onPress={() => void handleGenerate()}
            className="items-center rounded-xl bg-primary py-3 active:opacity-80 disabled:opacity-50"
          >
            <Text className="font-goat-semibold text-sm text-primary-foreground">
              {submitting ? gt("Generating…") : gt("Generate")}
            </Text>
          </Pressable>

          {latestResult ? (
            <MobileMediaGenCard
              environmentId={request.environmentId}
              threadId={request.threadId as never}
              itemId={latestResult.jobId as never}
              index={0}
              label={latestResult.prompt}
              data={{
                jobId: latestResult.jobId,
                kind: latestResult.kind,
                operation: latestResult.operation,
                status: "completed",
                provider: latestResult.provider,
                model: latestResult.model,
                attachmentId: latestResult.attachmentId,
                blobPath: latestResult.blobPath,
                savedPath: latestResult.savedPath,
                mimeType: latestResult.mimeType,
                width: latestResult.width,
                height: latestResult.height,
                durationMs: latestResult.durationMs,
                sha256: latestResult.sha256,
                prompt: latestResult.prompt,
                revisedPrompt: latestResult.revisedPrompt,
                aspectRatio: latestResult.aspectRatio,
                referenceCount: latestResult.referenceCount,
                keyframeCount: latestResult.keyframeCount,
                hasAudio: latestResult.hasAudio,
                transparentBackground: latestResult.transparentBackground,
              }}
            />
          ) : null}
        </ScrollView>
      </View>
    </Modal>
  );
}
