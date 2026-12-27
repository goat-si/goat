// Unified Bot Face Picker (Presets + Upload + AI Image Generation via BYOS/BYOK).
// Used across BotInspector (quick popover), Settings > Bots (IdentityCard), and NewBotDialog.
// Follows $dev-design neutral ink restraint (color only in faces, swatches, and focus rings).
import "../i18n/groups/botFace.ts";
import { useEffect, useId, useRef, useState } from "react";
import {
  BOT_AVATAR_CROPS,
  COLOR_IDS,
  COLORS,
  normalizeBotAvatarCrop,
  resolveBotColor,
  sanitizeBotAvatarPath,
  SHAPES,
  type BotAvatarCrop,
} from "@goat2/bot-face";
import type { BotFace, MediaCapabilitiesResponse, MediaModelCapability, MediaProviderChoice } from "@goat2/contracts-rs";
import { V1BotFaceAt } from "../surfaces.ts";
import { useWebT } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import "../motion/microMotion.css";
import {
  fetchMediaCapabilities,
  fetchMediaLibraryViaApi,
  generateImageViaApi,
  isMediaGenApiAvailable,
  withMachineQuery,
} from "../media-gen/api.ts";
import { openMediaStudio } from "../media-gen/studio.ts";
import { useMediaFileSrc } from "../media-gen/useMediaFileSrc.ts";
import {
  adoptMediaItemAsBotAvatar,
  BOT_AVATAR_ALLOWED_TYPES,
  BOT_AVATAR_MAX_BYTES,
  isBotAvatarApiAvailable,
  uploadBotAvatarImage,
} from "./botAvatarApi.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";

export type BotFacePickerTab = "face" | "generate" | "upload";
type PreviewState = "idle" | "reading" | "working" | "waiting" | "finished" | "sleeping";

const SHAPE_IDS = Object.keys(SHAPES);
const PREVIEW_STATES: readonly PreviewState[] = ["idle", "reading", "working", "waiting", "finished", "sleeping"];

const AVATAR_STYLE_CHIPS = [
  { id: "minimal", key: "botFace.ai.styleMinimal", directive: "clean minimal flat vector mascot icon, centered, crisp edges, uncluttered solid backdrop" },
  { id: "clay", key: "botFace.ai.styleClay", directive: "soft tactile 3D clay figurine portrait, gentle studio lighting, clean neutral backdrop" },
  { id: "pixel", key: "botFace.ai.stylePixel", directive: "crisp retro pixel art character avatar, centered square framing, clean palette" },
  { id: "ink", key: "botFace.ai.styleInk", directive: "modern editorial ink illustration portrait, expressive linework, subtle wash" },
  { id: "anime", key: "botFace.ai.styleAnime", directive: "warm soft illustrated character portrait, clean lines, expressive eyes, square avatar crop" },
  { id: "studio", key: "botFace.ai.styleStudio", directive: "crisp modern studio avatar portrait, balanced lighting, clean neutral backdrop" },
] as const;

type StyleChipId = (typeof AVATAR_STYLE_CHIPS)[number]["id"];

export interface BotFacePickerProps {
  readonly face: BotFace;
  readonly isMain: boolean;
  readonly botName: string;
  readonly disabled?: boolean | undefined;
  readonly compact?: boolean | undefined;
  /** False while the owner keeps the picker mounted but hidden (default true). */
  readonly visible?: boolean | undefined;
  /** Owning machine ID when editing a bot on another machine in the fleet (proxied over Pen 2). */
  readonly machineId?: string | null | undefined;
  readonly onChange: (next: BotFace) => void;
  readonly onOpenMediaSettings?: (() => void) | undefined;
}

interface GeneratedCandidate {
  readonly libraryItemId: string;
  readonly previewPath: string;
  readonly provider: string;
  readonly model: string;
}

function buildAvatarPrompt(botName: string, styleId: StyleChipId, customPrompt: string): string {
  const style = AVATAR_STYLE_CHIPS.find((c) => c.id === styleId)?.directive ?? AVATAR_STYLE_CHIPS[0].directive;
  const trimmed = customPrompt.trim();
  const subject = trimmed.length > 0 ? trimmed : `friendly AI assistant avatar for "${botName.trim() || "GOAT"}"`;
  return `Square profile avatar portrait: ${subject}. Style: ${style}. Centered face, no text, no watermark.`;
}

function formatProviderBadge(model: MediaModelCapability): string {
  const isByos =
    model.routeKind === "byos_cli" ||
    model.provider === "local_cli" ||
    model.provider === "codex_cli" ||
    model.provider === "antigravity_cli" ||
    model.provider === "grok_cli";
  if (isByos && !model.displayName.toLowerCase().includes("byos")) {
    return `${model.displayName} (BYOS)`;
  }
  return model.displayName;
}

export function BotFacePicker({
  face,
  isMain,
  botName,
  disabled = false,
  compact = false,
  visible = true,
  machineId = null,
  onChange,
  onOpenMediaSettings,
}: BotFacePickerProps) {
  const tr = useWebT();
  const ids = useId();
  const hasImage = sanitizeBotAvatarPath(face.imageUrl) !== null;
  const [tab, setTab] = useState<BotFacePickerTab>(hasImage ? "upload" : "face");
  const [previewState, setPreviewState] = useState<PreviewState>("idle");
  const [uploading, setUploading] = useState(false);
  const [generating, setGenerating] = useState(false);
  const [applying, setApplying] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [styleChip, setStyleChip] = useState<StyleChipId>("minimal");
  const [prompt, setPrompt] = useState("");
  const [caps, setCaps] = useState<MediaCapabilitiesResponse | null>(null);
  const [capsLoading, setCapsLoading] = useState(false);
  const capsRequestedForRef = useRef<string | null>(null);
  const [selectedModelKey, setSelectedModelKey] = useState<string>("");
  const [candidate, setCandidate] = useState<GeneratedCandidate | null>(null);
  const candidatePreviewSrc = useMediaFileSrc(
    candidate ? withMachineQuery(candidate.previewPath, machineId) : null,
  );
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const mountedRef = useRef(true);
  const actionAbortRef = useRef<AbortController | null>(null);

  // ratchet-allow react-effect-hooks -- aborts any in-flight avatar upload/generation when the picker unmounts.
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      actionAbortRef.current?.abort();
      actionAbortRef.current = null;
    };
  }, []);

  const beginActionAbort = (): AbortController => {
    actionAbortRef.current?.abort();
    const ctrl = new AbortController();
    actionAbortRef.current = ctrl;
    return ctrl;
  };

  const busy = disabled || uploading || generating || applying;
  const { paletteId: selectedColor } = resolveBotColor(face.color);
  const crop = normalizeBotAvatarCrop(face.imageCrop);
  const shapeChoices: readonly string[] = isMain ? ["goat", ...SHAPE_IDS] : SHAPE_IDS;
  const openMediaSetup = onOpenMediaSettings ?? (() => openMediaStudio());
  const machineScopeKey = machineId?.trim() || "__local__";

  // Fetch media-gen capabilities lazily when Generate tab opens (supports both BYOS CLI & BYOK, local & remote peers).
  // Without a usable model it asks again each time the tab is shown, since one may have been set up meanwhile.
  // ratchet-allow react-effect-hooks -- loads media generation capabilities once per machine scope when the Generate tab is opened
  useEffect(() => {
    if (!visible || tab !== "generate" || capsRequestedForRef.current === machineScopeKey || !isMediaGenApiAvailable()) return;
    capsRequestedForRef.current = machineScopeKey;
    let settled = false;
    const ctrl = new AbortController();
    setCaps(null);
    setCandidate(null);
    setCapsLoading(true);
    void fetchMediaCapabilities(ctrl.signal, machineId)
      .then((res) => {
        if (ctrl.signal.aborted) return;
        setCaps(res);
        setCapsLoading(false);
        const first = res.models.find(
          (m) => m.kind === "image" && m.configured && m.operations.includes("generate_image"),
        );
        settled = first !== undefined;
        setSelectedModelKey(first ? `${first.provider}::${first.modelId}` : "");
      })
      .catch(() => {
        if (!ctrl.signal.aborted) {
          setCaps({ models: [] } as unknown as MediaCapabilitiesResponse);
          setCapsLoading(false);
        }
      });
    return () => {
      ctrl.abort();
      if (!settled) capsRequestedForRef.current = null;
    };
  }, [machineId, machineScopeKey, tab, visible]);

  const availableImageModels = (caps?.models ?? []).filter(
    (m) => m.kind === "image" && m.configured && m.operations.includes("generate_image"),
  );
  const activeModel =
    availableImageModels.find((m) => `${m.provider}::${m.modelId}` === selectedModelKey) ??
    availableImageModels[0] ??
    null;

  const pickVectorFace = (patch: Partial<BotFace>) => {
    setError(null);
    const next: BotFace = {
      shape: patch.shape ?? face.shape,
      color: patch.color ?? face.color,
      goat: false,
    };
    onChange(next);
  };

  const resetToDefaultFace = () => {
    setError(null);
    setCandidate(null);
    onChange({
      shape: isMain ? "goat" : face.shape === "goat" ? "squircle" : face.shape,
      color: isMain ? "zinc" : face.color,
      goat: false,
    });
    setTab("face");
  };

  const shuffle = () => {
    const nextShape = SHAPE_IDS[Math.floor(Math.random() * SHAPE_IDS.length)] ?? face.shape;
    const nextColor = COLOR_IDS[Math.floor(Math.random() * COLOR_IDS.length)] ?? face.color;
    pickVectorFace({ shape: nextShape, color: nextColor });
  };

  const handleFile = async (file: File | undefined) => {
    if (!file || busy) return;
    setError(null);
    if (!BOT_AVATAR_ALLOWED_TYPES.includes(file.type as (typeof BOT_AVATAR_ALLOWED_TYPES)[number])) {
      setError(tr("botFace.upload.unsupportedType"));
      return;
    }
    if (file.size > BOT_AVATAR_MAX_BYTES) {
      setError(tr("botFace.upload.tooLarge"));
      return;
    }
    if (!isBotAvatarApiAvailable()) {
      setError(tr("botFace.upload.noHost"));
      return;
    }
    const ctrl = beginActionAbort();
    setUploading(true);
    try {
      const uploaded = await uploadBotAvatarImage(file, ctrl.signal, machineId);
      if (!mountedRef.current || ctrl.signal.aborted) return;
      onChange({
        shape: face.shape,
        color: face.color,
        goat: false,
        imageUrl: uploaded.avatarPath,
        imageCrop: crop,
      });
    } catch (err) {
      if (!mountedRef.current || ctrl.signal.aborted) return;
      const message = typeof err === "object" && err !== null && "message" in err && typeof (err as { message: unknown }).message === "string"
        ? localizeHostError((err as { message: string }).message)
        : tr("botFace.upload.failed");
      setError(message);
    }
    if (!mountedRef.current || ctrl.signal.aborted) return;
    setUploading(false);
    if (fileInputRef.current) fileInputRef.current.value = "";
  };

  const handleGenerate = async () => {
    if (busy || !activeModel) return;
    const ctrl = beginActionAbort();
    setError(null);
    setGenerating(true);
    try {
      const composedPrompt = buildAvatarPrompt(botName, styleChip, prompt);
      const res = await generateImageViaApi(
        null,
        {
          prompt: composedPrompt,
          provider: activeModel.provider as MediaProviderChoice,
          model: activeModel.modelId,
          aspectRatio: "1:1",
          referenceImages: [],
        },
        ctrl.signal,
        machineId,
      );
      if (!mountedRef.current || ctrl.signal.aborted) return;
      if (!res.libraryItemId) {
        setError(tr("botFace.ai.failed"));
      } else {
        // Look up short-lived preview URL from the owning machine's media library.
        const page = await fetchMediaLibraryViaApi("?kind=image&limit=10", ctrl.signal, machineId);
        if (!mountedRef.current || ctrl.signal.aborted) return;
        const item = page.items.find((entry) => entry.id === res.libraryItemId);
        const previewPath = item?.thumbUrl ?? item?.url ?? null;
        if (!previewPath) {
          setError(tr("botFace.ai.failed"));
        } else {
          setCandidate({
            libraryItemId: res.libraryItemId,
            previewPath,
            provider: res.provider,
            model: res.model,
          });
        }
      }
    } catch (err) {
      if (!mountedRef.current || ctrl.signal.aborted) return;
      const message = typeof err === "object" && err !== null && "message" in err && typeof (err as { message: unknown }).message === "string"
        ? localizeHostError((err as { message: string }).message)
        : tr("botFace.ai.failed");
      setError(message);
    }
    if (!mountedRef.current || ctrl.signal.aborted) return;
    setGenerating(false);
  };

  const handleApplyCandidate = async () => {
    if (!candidate || busy) return;
    const ctrl = beginActionAbort();
    setError(null);
    setApplying(true);
    try {
      const adopted = await adoptMediaItemAsBotAvatar(candidate.libraryItemId, ctrl.signal, machineId);
      if (!mountedRef.current || ctrl.signal.aborted) return;
      onChange({
        shape: face.shape,
        color: face.color,
        goat: false,
        imageUrl: adopted.avatarPath,
        imageCrop: crop,
      });
      setCandidate(null);
    } catch (err) {
      if (!mountedRef.current || ctrl.signal.aborted) return;
      const message = typeof err === "object" && err !== null && "message" in err && typeof (err as { message: unknown }).message === "string"
        ? localizeHostError((err as { message: string }).message)
        : tr("botFace.upload.failed");
      setError(message);
    }
    if (!mountedRef.current || ctrl.signal.aborted) return;
    setApplying(false);
  };

  const setCrop = (nextCrop: BotAvatarCrop) => {
    if (!hasImage || busy) return;
    onChange({ ...face, goat: false, imageCrop: nextCrop });
  };

  const stateLabel = (s: PreviewState): string => {
    switch (s) {
      case "idle": return tr("botFace.state.idle");
      case "reading": return tr("botFace.state.reading");
      case "working": return tr("botFace.state.working");
      case "waiting": return tr("botFace.state.waiting");
      case "finished": return tr("botFace.state.finished");
      case "sleeping": return tr("botFace.state.sleeping");
    }
  };

  const cropLabel = (c: BotAvatarCrop): string => {
    switch (c) {
      case "circle": return tr("botFace.crop.circle");
      case "rounded": return tr("botFace.crop.rounded");
      case "square": return tr("botFace.crop.square");
    }
  };

  const mediaHostAvailable = isMediaGenApiAvailable();

  return (
    <div className="bh-face-picker" data-bot-face-picker="" data-compact={compact ? "true" : undefined}>
      <div className="bh-face-picker-tabs">
        <div className="goat2-segmented" role="tablist" aria-label={tr("botFace.tabsLabel")}>
        {(
          [
            ["face", tr("botFace.tab.face")],
            ["generate", tr("botFace.tab.generate")],
            ["upload", tr("botFace.tab.upload")],
          ] as const
        ).map(([id, label]) => (
          <button
            key={id}
            type="button"
            role="tab"
            id={`${ids}-tab-${id}`}
            aria-selected={tab === id}
            data-face-tab={id}
            className="goat2-segment"
            onClick={() => {
              setTab(id);
              setError(null);
            }}
          >
            {label}
          </button>
        ))}
        </div>
        {(hasImage || (isMain && (face.shape !== "goat" || selectedColor !== "zinc"))) ? (
          <button
            type="button"
            data-face-reset=""
            disabled={busy}
            className="bh-face-picker-reset"
            onClick={resetToDefaultFace}
          >
            {tr("botFace.reset")}
          </button>
        ) : null}
      </div>

      {tab === "face" ? (
        <div className="bh-face-picker-body" role="tabpanel" aria-labelledby={`${ids}-tab-face`} data-face-panel="face">
          <div className="bh-face-preview-stage">
            <div className="bh-face-preview-box">
              <V1BotFaceAt
                shape={face.shape}
                color={face.color}
                main={isMain}
                size={compact ? 56 : 64}
                place="guide"
                state={previewState}
                seed={`${botName}:${face.shape}`}
              />
            </div>
            <div className="bh-face-preview-meta">
              <div className="goat2-segmented bh-face-choice" role="group" aria-label={tr("botFace.statePreviewLabel")}>
                {PREVIEW_STATES.map((s) => (
                  <button
                    key={s}
                    type="button"
                    data-face-preview-state={s}
                    aria-pressed={previewState === s}
                    className="goat2-segment"
                    onClick={() => setPreviewState(s)}
                  >
                    {stateLabel(s)}
                  </button>
                ))}
              </div>
              <button
                type="button"
                data-face-shuffle=""
                aria-label={tr("settings.bot.identity.shuffle")}
                disabled={busy}
                className="bh-button"
                data-variant="outline"
                onClick={shuffle}
              >
                {tr("settings.bot.identity.shuffle")}
              </button>
            </div>
          </div>

          <div className="bh-face-section-label">{tr("settings.bot.identity.shape")}</div>
          <div role="group" aria-label={tr("settings.bot.identity.shape")} className="bh-face-shape-grid">
            {shapeChoices.map((s) => {
              const on = !hasImage && face.shape === s;
              return (
                <button
                  key={s}
                  type="button"
                  data-shape={s}
                  aria-label={tr("settings.bot.identity.shapeAria", { shape: s })}
                  aria-pressed={on}
                  disabled={busy}
                  className="bh-face-shape-btn"
                  onClick={() => pickVectorFace({ shape: s })}
                >
                  <V1BotFaceAt
                    shape={s}
                    color={on ? face.color : "slate"}
                    main={s === "goat"}
                    size={28}
                    place="list"
                    state="idle"
                  />
                </button>
              );
            })}
          </div>

          <div className="bh-face-section-label">{tr("settings.bot.identity.color")}</div>
          <div role="group" aria-label={tr("settings.bot.identity.color")} className="bh-face-color-row">
            {COLOR_IDS.map((c) => {
              const on = !hasImage && selectedColor === c;
              return (
                <button
                  key={c}
                  type="button"
                  data-color={c}
                  aria-label={tr("settings.bot.identity.colorAria", { color: COLORS[c].label })}
                  aria-pressed={on}
                  disabled={busy}
                  className="bh-face-color-swatch"
                  style={{ backgroundColor: COLORS[c].hex }}
                  onClick={() => pickVectorFace({ color: c })}
                />
              );
            })}
          </div>
        </div>
      ) : null}

      {tab === "generate" ? (
        <div className="bh-face-picker-body" role="tabpanel" aria-labelledby={`${ids}-tab-generate`} data-face-panel="generate">
          {!mediaHostAvailable ? (
            <div className="bh-face-ai-empty" data-face-ai-unavailable="">
              <p>{tr("botFace.ai.noHost")}</p>
            </div>
          ) : capsLoading ? (
            <div className="bh-face-ai-empty" role="status" aria-busy="true" data-face-ai-loading="">
              <p>{tr("botFace.ai.checking")}</p>
              <div data-goat-skeleton-delay="" aria-hidden="true" style={{ display: "flex", flexDirection: "column", gap: 6, marginTop: 4, width: "100%", maxWidth: 220 }}>
                <span className="goat2-skeleton-bar" style={{ height: 12, width: "80%" }} />
                <span className="goat2-skeleton-bar" style={{ height: 12, width: "56%" }} />
              </div>
            </div>
          ) : availableImageModels.length === 0 ? (
            <div className="bh-face-ai-empty" data-face-ai-setup="">
              <p>{tr("botFace.ai.noModel")}</p>
              <button
                type="button"
                className="bh-button"
                data-variant="outline"
                data-face-ai-open-settings=""
                onClick={openMediaSetup}
              >
                {tr("botFace.ai.openSetup")}
              </button>
            </div>
          ) : (
            <>
              <div className="bh-face-ai-model-row">
                <span className="bh-face-section-label">{tr("botFace.ai.modelLabel")}</span>
                {availableImageModels.length > 1 ? (
                  <div className="goat2-segmented bh-face-choice" role="group" aria-label={tr("botFace.ai.modelLabel")}>
                    {availableImageModels.map((m) => {
                      const key = `${m.provider}::${m.modelId}`;
                      const on = activeModel && `${activeModel.provider}::${activeModel.modelId}` === key;
                      return (
                        <button
                          key={key}
                          type="button"
                          data-face-ai-model={key}
                          aria-pressed={Boolean(on)}
                          disabled={busy}
                          className="goat2-segment"
                          onClick={() => setSelectedModelKey(key)}
                        >
                          {formatProviderBadge(m)}
                        </button>
                      );
                    })}
                  </div>
                ) : activeModel ? (
                  <span className="bh-face-ai-active-model" data-face-ai-active-model="">
                    {formatProviderBadge(activeModel)}
                  </span>
                ) : null}
              </div>

              <div className="bh-face-section-label">{tr("botFace.ai.styleLabel")}</div>
              <div className="goat2-segmented bh-face-choice" role="group" aria-label={tr("botFace.ai.styleLabel")}>
                {AVATAR_STYLE_CHIPS.map((chip) => (
                  <button
                    key={chip.id}
                    type="button"
                    data-face-ai-style={chip.id}
                    aria-pressed={styleChip === chip.id}
                    disabled={busy}
                    className="goat2-segment"
                    onClick={() => setStyleChip(chip.id)}
                  >
                    {tr(chip.key)}
                  </button>
                ))}
              </div>

              <label htmlFor={`${ids}-prompt`} className="bh-face-section-label">
                {tr("botFace.ai.promptLabel")}
              </label>
              <textarea
                id={`${ids}-prompt`}
                data-face-ai-prompt=""
                rows={2}
                maxLength={400}
                disabled={busy}
                value={prompt}
                placeholder={tr("botFace.ai.promptPlaceholder", { name: botName.trim() || "GOAT" })}
                onChange={(e) => setPrompt(e.target.value)}
                onKeyDown={(e) => {
                  if (isImeComposingEvent(e)) return;
                  if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
                    e.preventDefault();
                    void handleGenerate();
                  }
                }}
                className="bh-face-ai-textarea"
              />

              {candidate ? (
                <div className="bh-face-ai-preview-card" data-face-ai-preview="">
                  {candidatePreviewSrc ? (
                    <img
                      src={candidatePreviewSrc}
                      alt={tr("botFace.ai.previewAlt")}
                      referrerPolicy="no-referrer"
                      className="bh-face-ai-preview-img"
                      style={{
                        borderRadius: crop === "circle" ? "9999px" : crop === "rounded" ? "20%" : "8%",
                      }}
                    />
                  ) : null}
                  <div className="bh-face-ai-preview-actions">
                    <button
                      type="button"
                      className="bh-button"
                      data-variant="primary"
                      data-face-ai-apply=""
                      disabled={busy}
                      onClick={() => void handleApplyCandidate()}
                    >
                      {applying ? tr("botFace.ai.applying") : tr("botFace.ai.apply")}
                    </button>
                    <button
                      type="button"
                      className="bh-button"
                      data-variant="outline"
                      data-face-ai-regenerate=""
                      disabled={busy}
                      onClick={() => void handleGenerate()}
                    >
                      {generating ? tr("botFace.ai.generating") : tr("botFace.ai.regenerate")}
                    </button>
                    <button
                      type="button"
                      className="bh-button"
                      data-variant="quiet"
                      data-face-ai-discard=""
                      disabled={busy}
                      onClick={() => setCandidate(null)}
                    >
                      {tr("botFace.ai.discard")}
                    </button>
                  </div>
                </div>
              ) : (
                <div className="bh-face-ai-footer">
                  <span className="bh-face-ai-hint">{tr("botFace.ai.squareHint")}</span>
                  <button
                    type="button"
                    className="bh-button"
                    data-variant="primary"
                    data-face-ai-generate=""
                    disabled={busy || !activeModel}
                    onClick={() => void handleGenerate()}
                  >
                    {generating ? tr("botFace.ai.generating") : tr("botFace.ai.generate")}
                  </button>
                </div>
              )}
            </>
          )}
        </div>
      ) : null}

      {tab === "upload" ? (
        <div className="bh-face-picker-body" role="tabpanel" aria-labelledby={`${ids}-tab-upload`} data-face-panel="upload">
          <input
            ref={fileInputRef}
            type="file"
            accept="image/png,image/jpeg,image/webp,image/gif"
            className="bh-sr-only"
            data-face-upload-input=""
            onChange={(e) => void handleFile(e.target.files?.[0])}
          />
          {hasImage ? (
            <div className="bh-face-upload-current">
              <V1BotFaceAt
                shape={face.shape}
                color={face.color}
                imageUrl={face.imageUrl}
                imageCrop={crop}
                main={isMain}
                size={64}
                place="header"
                state="idle"
                machineId={machineId}
              />
              <div className="bh-face-upload-controls">
                <div className="bh-face-section-label">{tr("botFace.crop.label")}</div>
                <div className="goat2-segmented bh-face-choice" role="group" aria-label={tr("botFace.crop.label")}>
                  {BOT_AVATAR_CROPS.map((c) => (
                    <button
                      key={c}
                      type="button"
                      data-face-crop={c}
                      aria-pressed={crop === c}
                      disabled={busy}
                      className="goat2-segment"
                      onClick={() => setCrop(c)}
                    >
                      {cropLabel(c)}
                    </button>
                  ))}
                </div>
              </div>
            </div>
          ) : null}

          <button
            type="button"
            data-face-upload-drop=""
            disabled={busy}
            className="bh-face-upload-drop"
            onClick={() => fileInputRef.current?.click()}
            onDragOver={(e) => e.preventDefault()}
            onDrop={(e) => {
              e.preventDefault();
              void handleFile(e.dataTransfer.files?.[0]);
            }}
          >
            <span className="bh-face-upload-title">
              {uploading ? tr("botFace.upload.uploading") : tr("botFace.upload.drop")}
            </span>
            <span className="bh-face-upload-sub">{tr("botFace.upload.types")}</span>
          </button>

          {hasImage ? (
            <button
              type="button"
              data-face-reset-animated=""
              disabled={busy}
              className="bh-button"
              data-variant="quiet"
              onClick={resetToDefaultFace}
            >
              {tr("botFace.upload.resetToFace")}
            </button>
          ) : null}
        </div>
      ) : null}

      {error ? (
        <div role="alert" data-face-picker-error="" className="bh-face-picker-error">
          {error}
        </div>
      ) : null}
    </div>
  );
}
