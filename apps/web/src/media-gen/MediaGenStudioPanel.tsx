import { useEffect, useRef, useState } from "react";
import type {
  MediaGenerationResult,
  MediaOperation,
  MediaProviderChoice,
  MediaVideoKeyframe,
} from "@goat2/contracts-rs";
import {
  defaultMediaModel,
  filterMediaModels,
  validateMediaImageRequest,
  validateMediaVideoRequest,
  type MediaGenCardData,
} from "@goat2/client";
import { useWebT } from "../i18n/index.ts";
import {
  editImageViaApi,
  generateImageViaApi,
  generateVideoViaApi,
} from "./api.ts";
import { useMediaCapabilities } from "./capabilitiesStore.ts";
import {
  closeMediaGenStudio,
  requestOpenMediaGenStudio,
  useMediaGenStudioRequest,
  type MediaGenStudioRequest,
} from "./events.ts";
import { CloseSmallIcon, MediaStudioIcon } from "./icons.tsx";
import { MediaGenCard } from "./MediaGenCard.tsx";

function newMediaClientRequestId(): string {
  return `mg-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

function toProviderChoice(provider: string | undefined): MediaProviderChoice | undefined {
  if (provider === "openai" || provider === "google" || provider === "xai") return provider;
  return undefined;
}

function resultToCardData(res: MediaGenerationResult): MediaGenCardData {
  return {
    jobId: res.jobId,
    kind: res.kind,
    operation: res.operation,
    status: "completed",
    provider: res.provider,
    model: res.model,
    attachmentId: res.attachmentId,
    blobPath: res.blobPath,
    savedPath: res.savedPath,
    mimeType: res.mimeType,
    width: res.width,
    height: res.height,
    durationMs: res.durationMs,
    sha256: res.sha256,
    prompt: res.prompt,
    revisedPrompt: res.revisedPrompt,
    aspectRatio: res.aspectRatio,
    referenceCount: res.referenceCount,
    keyframeCount: res.keyframeCount,
    hasAudio: res.hasAudio,
    transparentBackground: res.transparentBackground,
  };
}

export function MediaGenStudioTrigger({
  threadId,
  disabled = false,
}: {
  readonly threadId: string | null;
  readonly disabled?: boolean | undefined;
}) {
  const t = useWebT();
  const active = useMediaGenStudioRequest(threadId);
  if (!threadId) return null;

  function handleToggle() {
    if (active) {
      closeMediaGenStudio(threadId ?? undefined);
    } else if (threadId) {
      requestOpenMediaGenStudio({ threadId, operation: "generate_image" });
    }
  }

  return (
    <button
      type="button"
      data-media-gen-trigger="true"
      aria-label={t("mediaGen.studio.trigger")}
      aria-pressed={active !== null}
      disabled={disabled}
      onClick={handleToggle}
      className="inline-flex size-7 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-muted/60 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-40"
    >
      <MediaStudioIcon className="size-3.5" />
    </button>
  );
}

export function MediaGenStudioDock({ threadId }: { readonly threadId: string | null }) {
  const request = useMediaGenStudioRequest(threadId);
  if (!request) return null;
  return <MediaGenStudioPanel key={request.nonce} request={request} />;
}

export function MediaGenStudioPanel({ request }: { readonly request: MediaGenStudioRequest }) {
  const t = useWebT();
  const caps = useMediaCapabilities();
  const [operation, setOperation] = useState<MediaOperation>(request.operation);
  const [prompt, setPrompt] = useState(request.prompt ?? "");
  const [selectedModelId, setSelectedModelId] = useState(request.model ?? "");
  const [aspectRatio, setAspectRatio] = useState(request.aspectRatio ?? "");
  const [resolution, setResolution] = useState(request.resolution ?? "");
  const [durationSeconds, setDurationSeconds] = useState("6");
  const [transparentBg, setTransparentBg] = useState(false);
  const [includeAudio, setIncludeAudio] = useState(true);
  const [outputPath, setOutputPath] = useState(request.outputPath ?? "");
  const [maskPath, setMaskPath] = useState("");
  const [firstFramePath, setFirstFramePath] = useState("");
  const [lastFramePath, setLastFramePath] = useState("");
  const [sourceVideoPath, setSourceVideoPath] = useState("");
  const [refDraft, setRefDraft] = useState("");
  const [references, setReferences] = useState<ReadonlyArray<string>>(
    request.referenceImage ? [request.referenceImage] : [],
  );
  const [kfPathDraft, setKfPathDraft] = useState("");
  const [kfTimeDraft, setKfTimeDraft] = useState("2");
  const [keyframes, setKeyframes] = useState<ReadonlyArray<MediaVideoKeyframe>>([]);
  const activeRequest = useRef<AbortController | null>(null);
  // ratchet-allow react-effect-hooks -- closing the studio aborts the in-flight host request so its paid-vendor slot is freed.
  useEffect(() => () => {
    activeRequest.current?.abort();
    activeRequest.current = null;
  }, []);
  const [submitting, setSubmitting] = useState(false);
  const [errorText, setErrorText] = useState<string | null>(null);
  const [latestResult, setLatestResult] = useState<MediaGenerationResult | null>(null);

  const models = filterMediaModels(caps.data, operation);
  const activeModel =
    models.find((m) => m.modelId === selectedModelId) ?? defaultMediaModel(caps.data, operation);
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
    setErrorText(null);
    const trimmedPrompt = prompt.trim();
    const trimmedOut = outputPath.trim() || undefined;
    const provider = toProviderChoice(activeModel?.provider);
    const model = activeModel?.modelId;

    if (isVideo) {
      const parsedDuration = Number.parseInt(durationSeconds, 10);
      const args = {
        prompt: trimmedPrompt,
        ...(provider ? { provider } : {}),
        ...(model ? { model } : {}),
        ...(firstFramePath.trim() ? { imagePath: firstFramePath.trim() } : {}),
        ...(lastFramePath.trim() ? { lastFramePath: lastFramePath.trim() } : {}),
        ...(keyframes.length > 0 ? { keyframes: [...keyframes] } : {}),
        ...(references.length > 0 ? { referenceImages: [...references] } : {}),
        ...(Number.isFinite(parsedDuration) && parsedDuration > 0
          ? { durationSeconds: parsedDuration }
          : {}),
        ...(aspectRatio ? { aspectRatio } : {}),
        ...(resolution ? { resolution } : {}),
        audio: includeAudio,
        ...(sourceVideoPath.trim() ? { sourceVideoPath: sourceVideoPath.trim() } : {}),
        ...(trimmedOut ? { outputPath: trimmedOut } : {}),
        clientRequestId: newMediaClientRequestId(),
      };
      const issues = validateMediaVideoRequest(args, activeModel);
      if (issues.length > 0) {
        setErrorText(issues[0]?.message ?? "Invalid video request.");
        return;
      }
      activeRequest.current?.abort();
      const controller = new AbortController();
      activeRequest.current = controller;
      setSubmitting(true);
      try {
        const res = await generateVideoViaApi(request.threadId, args, controller.signal);
        if (!controller.signal.aborted) setLatestResult(res);
      } catch (err: unknown) {
        if (!controller.signal.aborted && !(err instanceof Error && err.name === "AbortError")) {
          setErrorText(extractApiErrorMessage(err));
        }
      }
      if (activeRequest.current === controller) {
        activeRequest.current = null;
        setSubmitting(false);
      }
      return;
    }

    const baseArgs = {
      prompt: trimmedPrompt,
      ...(provider ? { provider } : {}),
      ...(model ? { model } : {}),
      ...(references.length > 0 ? { referenceImages: [...references] } : {}),
      ...(aspectRatio ? { aspectRatio } : {}),
      ...(resolution ? { resolution } : {}),
      ...(transparentBg ? { transparentBackground: true } : {}),
      ...(trimmedOut ? { outputPath: trimmedOut } : {}),
      ...(isEdit && maskPath.trim() ? { maskPath: maskPath.trim() } : {}),
      clientRequestId: newMediaClientRequestId(),
    };
    const issues = validateMediaImageRequest(baseArgs, activeModel);
    if (issues.length > 0) {
      setErrorText(issues[0]?.message ?? "Invalid image request.");
      return;
    }
    activeRequest.current?.abort();
    const controller = new AbortController();
    activeRequest.current = controller;
    setSubmitting(true);
    try {
      const res = isEdit
        ? await editImageViaApi(request.threadId, baseArgs, controller.signal)
        : await generateImageViaApi(request.threadId, baseArgs, controller.signal);
      if (!controller.signal.aborted) setLatestResult(res);
    } catch (err: unknown) {
      if (!controller.signal.aborted && !(err instanceof Error && err.name === "AbortError")) {
        setErrorText(extractApiErrorMessage(err));
      }
    }
    if (activeRequest.current === controller) {
      activeRequest.current = null;
      setSubmitting(false);
    }
  }

  return (
    <section
      data-media-gen-studio="true"
      aria-label={t("mediaGen.studio.title")}
      className="mx-auto mb-2 w-full max-w-[672px] px-[clamp(16px,4.5cqi,48px)]"
    >
      <div className="overflow-hidden rounded-[12px] border border-border/70 bg-card text-card-foreground">
        <div className="flex items-center justify-between gap-2 border-b border-border/50 px-3 py-2">
          <div className="flex items-center gap-2">
            <span className="text-xs font-medium text-foreground">{t("mediaGen.studio.title")}</span>
            <div
              role="tablist"
              aria-label={t("mediaGen.studio.title")}
              className="inline-flex rounded-md border border-border/60 bg-muted/40 p-0.5 text-[11px]"
            >
              {(
                [
                  ["generate_image", "mediaGen.studio.modeImage"],
                  ["edit_image", "mediaGen.studio.modeEdit"],
                  ["generate_video", "mediaGen.studio.modeVideo"],
                ] as const
              ).map(([op, labelKey]) => (
                <button
                  key={op}
                  type="button"
                  role="tab"
                  aria-selected={operation === op}
                  onClick={() => {
                    setOperation(op);
                    setSelectedModelId("");
                    setErrorText(null);
                  }}
                  className={
                    operation === op
                      ? "rounded-[5px] bg-background px-2 py-0.5 font-medium text-foreground shadow-2xs"
                      : "rounded-[5px] px-2 py-0.5 text-muted-foreground hover:text-foreground"
                  }
                >
                  {t(labelKey)}
                </button>
              ))}
            </div>
          </div>
          <button
            type="button"
            aria-label={t("mediaGen.studio.close")}
            onClick={() => closeMediaGenStudio(request.threadId)}
            className="inline-flex size-6 items-center justify-center rounded-md text-muted-foreground hover:bg-muted/60 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          >
            <CloseSmallIcon className="size-3.5" />
          </button>
        </div>

        <div className="space-y-2.5 p-3 text-xs">
          {caps.error === "no_host" ? (
            <p className="rounded-md border border-border/50 bg-muted/35 px-2.5 py-2 text-muted-foreground">
              {t("mediaGen.studio.noHostHint")}
            </p>
          ) : null}

          {activeModel && !activeModel.configured && activeModel.requiredSecretName ? (
            <p className="rounded-md border border-border/60 bg-muted/35 px-2.5 py-1.5 text-[11px] text-muted-foreground">
              {t("mediaGen.studio.noKeyHint", {
                secret: activeModel.requiredSecretName,
                model: activeModel.displayName,
              })}
            </p>
          ) : null}

          <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
            <label className="flex flex-col gap-1">
              <span className="text-[11px] text-muted-foreground">{t("mediaGen.studio.model")}</span>
              <select
                value={activeModel?.modelId ?? ""}
                onChange={(e) => setSelectedModelId(e.target.value)}
                className="h-8 rounded-md border border-border bg-background px-2 text-xs text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
              >
                {models.map((m) => (
                  <option key={m.modelId} value={m.modelId}>
                    {m.displayName} ({m.provider})
                  </option>
                ))}
              </select>
            </label>

            <label className="flex flex-col gap-1">
              <span className="text-[11px] text-muted-foreground">{t("mediaGen.studio.outputPath")}</span>
              <input
                type="text"
                value={outputPath}
                onChange={(e) => setOutputPath(e.target.value)}
                placeholder={
                  isVideo
                    ? t("mediaGen.studio.outputPathPlaceholderVideo")
                    : t("mediaGen.studio.outputPathPlaceholder")
                }
                className="h-8 rounded-md border border-border bg-background px-2 font-mono text-xs text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
              />
            </label>
          </div>

          <label className="flex flex-col gap-1">
            <span className="text-[11px] text-muted-foreground">{t("mediaGen.studio.promptLabel")}</span>
            <textarea
              rows={2}
              value={prompt}
              onChange={(e) => setPrompt(e.target.value)}
              placeholder={
                isVideo
                  ? t("mediaGen.studio.promptPlaceholderVideo")
                  : isEdit
                    ? t("mediaGen.studio.promptPlaceholderEdit")
                    : t("mediaGen.studio.promptPlaceholderImage")
              }
              className="w-full resize-y rounded-md border border-border bg-background px-2.5 py-1.5 text-xs text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
            />
          </label>

          <div className="flex flex-wrap items-end gap-2">
            {activeModel && activeModel.aspectRatios.length > 0 ? (
              <label className="flex flex-col gap-1">
                <span className="text-[11px] text-muted-foreground">{t("mediaGen.studio.aspectRatio")}</span>
                <select
                  value={aspectRatio}
                  onChange={(e) => setAspectRatio(e.target.value)}
                  className="h-7 rounded-md border border-border bg-background px-2 font-mono text-[11px] text-foreground"
                >
                  <option value="">{t("mediaGen.studio.auto")}</option>
                  {activeModel.aspectRatios.map((ar) => (
                    <option key={ar} value={ar}>
                      {ar}
                    </option>
                  ))}
                </select>
              </label>
            ) : null}

            {activeModel && activeModel.resolutions.length > 0 ? (
              <label className="flex flex-col gap-1">
                <span className="text-[11px] text-muted-foreground">{t("mediaGen.studio.resolution")}</span>
                <select
                  value={resolution}
                  onChange={(e) => setResolution(e.target.value)}
                  className="h-7 rounded-md border border-border bg-background px-2 font-mono text-[11px] text-foreground"
                >
                  <option value="">{t("mediaGen.studio.auto")}</option>
                  {activeModel.resolutions.map((res) => (
                    <option key={res} value={res}>
                      {res}
                    </option>
                  ))}
                </select>
              </label>
            ) : null}

            {isVideo && activeModel && activeModel.durationsSeconds.length > 0 ? (
              <label className="flex flex-col gap-1">
                <span className="text-[11px] text-muted-foreground">{t("mediaGen.studio.duration")}</span>
                <select
                  value={durationSeconds}
                  onChange={(e) => setDurationSeconds(e.target.value)}
                  className="h-7 rounded-md border border-border bg-background px-2 font-mono text-[11px] text-foreground"
                >
                  {activeModel.durationsSeconds.map((sec) => (
                    <option key={sec} value={String(sec)}>
                      {sec}s
                    </option>
                  ))}
                </select>
              </label>
            ) : null}

            {!isVideo && activeModel?.supportsTransparentBackground ? (
              <label className="inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-md border border-border/60 bg-muted/30 px-2 text-[11px] text-foreground">
                <input
                  type="checkbox"
                  checked={transparentBg}
                  onChange={(e) => setTransparentBg(e.target.checked)}
                  className="accent-foreground"
                />
                <span>{t("mediaGen.studio.transparentBg")}</span>
              </label>
            ) : null}

            {isVideo && activeModel?.supportsAudio ? (
              <label className="inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-md border border-border/60 bg-muted/30 px-2 text-[11px] text-foreground">
                <input
                  type="checkbox"
                  checked={includeAudio}
                  onChange={(e) => setIncludeAudio(e.target.checked)}
                  className="accent-foreground"
                />
                <span>{t("mediaGen.studio.includeAudio")}</span>
              </label>
            ) : null}
          </div>

          {isEdit && activeModel?.supportsMask ? (
            <label className="flex flex-col gap-1">
              <span className="text-[11px] text-muted-foreground">{t("mediaGen.studio.maskPath")}</span>
              <input
                type="text"
                value={maskPath}
                onChange={(e) => setMaskPath(e.target.value)}
                placeholder={t("mediaGen.studio.maskPlaceholder")}
                className="h-7 rounded-md border border-border bg-background px-2 font-mono text-xs text-foreground"
              />
            </label>
          ) : null}

          <div className="space-y-1">
            <span className="text-[11px] text-muted-foreground">{t("mediaGen.studio.references")}</span>
            <div className="flex items-center gap-1.5">
              <input
                type="text"
                value={refDraft}
                onChange={(e) => setRefDraft(e.target.value)}
                placeholder={t("mediaGen.studio.referencePlaceholder")}
                className="h-7 min-w-0 flex-1 rounded-md border border-border bg-background px-2 font-mono text-xs text-foreground"
              />
              <button
                type="button"
                onClick={handleAddReference}
                className="h-7 shrink-0 rounded-md border border-border/60 bg-background px-2 text-[11px] text-foreground hover:bg-muted/60"
              >
                {t("mediaGen.studio.addReference")}
              </button>
            </div>
            {references.length > 0 ? (
              <div className="flex flex-wrap gap-1 pt-0.5">
                {references.map((refPath) => (
                  <span
                    key={refPath}
                    className="inline-flex items-center gap-1 rounded-md border border-border/60 bg-muted/40 px-1.5 py-0.5 font-mono text-[11px] text-foreground"
                  >
                    <span className="max-w-[14rem] truncate">{refPath}</span>
                    <button
                      type="button"
                      aria-label={t("mediaGen.studio.removeItem")}
                      onClick={() => setReferences((prev) => prev.filter((p) => p !== refPath))}
                      className="text-muted-foreground hover:text-foreground"
                    >
                      <CloseSmallIcon className="size-3" />
                    </button>
                  </span>
                ))}
              </div>
            ) : null}
          </div>

          {isVideo ? (
            <div className="space-y-2 rounded-lg border border-border/50 bg-muted/20 p-2">
              <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                <label className="flex flex-col gap-1">
                  <span className="text-[11px] text-muted-foreground">{t("mediaGen.studio.firstFrame")}</span>
                  <input
                    type="text"
                    value={firstFramePath}
                    onChange={(e) => setFirstFramePath(e.target.value)}
                    placeholder={t("mediaGen.studio.firstFramePlaceholder")}
                    className="h-7 rounded-md border border-border bg-background px-2 font-mono text-xs text-foreground"
                  />
                </label>
                <label className="flex flex-col gap-1">
                  <span className="text-[11px] text-muted-foreground">{t("mediaGen.studio.lastFrame")}</span>
                  <input
                    type="text"
                    value={lastFramePath}
                    onChange={(e) => setLastFramePath(e.target.value)}
                    placeholder={t("mediaGen.studio.lastFramePlaceholder")}
                    className="h-7 rounded-md border border-border bg-background px-2 font-mono text-xs text-foreground"
                  />
                </label>
              </div>
              {activeModel && activeModel.maxKeyframes > 0 ? (
                <div className="space-y-1">
                  <span className="text-[11px] text-muted-foreground">{t("mediaGen.studio.keyframes")}</span>
                  <div className="flex items-center gap-1.5">
                    <input
                      type="text"
                      value={kfPathDraft}
                      onChange={(e) => setKfPathDraft(e.target.value)}
                      placeholder={t("mediaGen.studio.keyframePathPlaceholder")}
                      className="h-7 min-w-0 flex-1 rounded-md border border-border bg-background px-2 font-mono text-xs text-foreground"
                    />
                    <input
                      type="number"
                      step="0.5"
                      min="0"
                      value={kfTimeDraft}
                      onChange={(e) => setKfTimeDraft(e.target.value)}
                      placeholder={t("mediaGen.studio.keyframeTimePlaceholder")}
                      className="h-7 w-16 rounded-md border border-border bg-background px-2 font-mono text-xs text-foreground"
                    />
                    <button
                      type="button"
                      onClick={handleAddKeyframe}
                      className="h-7 shrink-0 rounded-md border border-border/60 bg-background px-2 text-[11px] text-foreground hover:bg-muted/60"
                    >
                      {t("mediaGen.studio.addKeyframe")}
                    </button>
                  </div>
                  {keyframes.length > 0 ? (
                    <div className="flex flex-wrap gap-1 pt-0.5">
                      {keyframes.map((kf, idx) => (
                        <span
                          key={`${kf.imagePath}:${kf.timestampSeconds}:${idx}`}
                          className="inline-flex items-center gap-1 rounded-md border border-border/60 bg-muted/40 px-1.5 py-0.5 font-mono text-[11px] text-foreground"
                        >
                          <span>@{kf.timestampSeconds}s</span>
                          <span className="max-w-[10rem] truncate">{kf.imagePath}</span>
                          <button
                            type="button"
                            aria-label={t("mediaGen.studio.removeItem")}
                            onClick={() => setKeyframes((prev) => prev.filter((_, i) => i !== idx))}
                            className="text-muted-foreground hover:text-foreground"
                          >
                            <CloseSmallIcon className="size-3" />
                          </button>
                        </span>
                      ))}
                    </div>
                  ) : null}
                </div>
              ) : null}
              {activeModel && (activeModel.supportsVideoEdit || activeModel.supportsVideoExtend) ? (
                <label className="flex flex-col gap-1">
                  <span className="text-[11px] text-muted-foreground">{t("mediaGen.studio.sourceVideo")}</span>
                  <input
                    type="text"
                    value={sourceVideoPath}
                    onChange={(e) => setSourceVideoPath(e.target.value)}
                    placeholder={t("mediaGen.studio.sourceVideoPlaceholder")}
                    className="h-7 rounded-md border border-border bg-background px-2 font-mono text-xs text-foreground"
                  />
                </label>
              ) : null}
            </div>
          ) : null}

          {errorText ? (
            <div role="alert" className="text-xs text-destructive">
              {errorText}
            </div>
          ) : null}

          <div className="flex items-center justify-end gap-2 pt-0.5">
            <button
              type="button"
              disabled={submitting}
              onClick={() => void handleGenerate()}
              className="inline-flex h-8 items-center rounded-md bg-foreground px-3 text-xs font-medium text-background transition-opacity hover:opacity-90 disabled:opacity-50"
            >
              {submitting ? t("mediaGen.studio.generating") : t("mediaGen.studio.generate")}
            </button>
          </div>

          {latestResult ? (
            <MediaGenCard threadId={request.threadId} data={resultToCardData(latestResult)} />
          ) : null}
        </div>
      </div>
    </section>
  );
}

function extractApiErrorMessage(err: unknown): string {
  if (typeof err === "object" && err !== null && "message" in err && typeof err.message === "string") {
    return err.message;
  }
  return "Media generation failed.";
}
