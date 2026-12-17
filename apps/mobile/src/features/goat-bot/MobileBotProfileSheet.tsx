import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import type { BotProfile, RuntimeMode } from "@goat2/contracts";
import {
  BOT_AVATAR_CROPS,
  COLORS,
  faceFromId,
  normalizeBotAvatarCrop,
  SHAPES,
  type BotAvatarCrop,
} from "@goat2/bot-face/shapes";
import { botProfileChanges, type BotProfileValues } from "@goat2/client-runtime/state/channels";
import { useEffect, useDeferredValue, useRef, useState, type ReactNode } from "react";
import { SymbolView } from "../../components/ui/AppSymbol";
import { MobileBotColorField } from "./MobileBotColorField";
import { MobileSheetSafeArea } from "./MobileSheetSafeArea";
import { MobileBotFacePreset, mobileBotShape, type MobileBotShape } from "./MobileBotFacePreset";
import { GoatBotFace, GoatBotFaceAvatar } from "./GoatBotFace";
import type { MobileBotAvatarActions } from "./useMobileBotAvatarActions";
import { goatBotAccent } from "@goat2/client-runtime/goatBot";
import { uuidv4 } from "../../lib/uuid";
import {
  Pressable,
  ScrollView,
  Switch,
  Text,
  TextInput,
  type TextInputInstance,
  View,
} from "react-native";
import { AdaptiveSheetContainer } from "../../components/ui/AdaptiveSheetContainer";

const INPUT = "rounded-lg border border-border-subtle px-3 py-2 text-base text-foreground";

/** Name, avatar and purpose of a GOAT Bot; `onSubmit` resolves to an error to show, or null. */
export function MobileBotProfileSheet(props: {
  readonly mode: "edit" | "create";
  readonly isMainBot?: boolean | undefined;
  readonly initial: BotProfileValues;
  readonly canSubmit: boolean;
  readonly onSubmit: (changes: Partial<BotProfileValues>) => Promise<string | null>;
  readonly onClose: () => void;
  /** More fields after the profile, such as a new bot's model. */
  readonly children?: ReactNode;
  readonly machineRow?: ReactNode;
  /** One of those fields changed, so a save goes through with no profile change. */
  readonly extraChanged?: boolean;
  /** The server stores a member's colour; absent or false shows no swatches and sends none. */
  readonly colorEditable?: boolean | undefined;
  readonly instructionsEditable?: boolean;
  readonly tools?: BotProfile["tools"] | null;
  /** Starts the name field from words typed elsewhere; changes still count against `initial`. */
  readonly draftName?: string | undefined;
  /** Why `canSubmit` is false, shown by Save while it is off for that reason. */
  readonly unavailableReason?: string | undefined;
  /** Optional photo upload & AI avatar generation bridge (Pen-connected host). */
  readonly avatarActions?: MobileBotAvatarActions | undefined;
}) {
  const gt = useSafeGT();
  // Compare edits with the same snapshot that seeded the form. A live refresh must
  // never turn an untouched field into a write that reverses another client's edit.
  const [initial] = useState(props.initial);
  const [name, setName] = useState(props.draftName ?? initial.name);
  const [defaultFace] = useState(() => faceFromId(uuidv4()));
  const [avatar, setAvatar] = useState(initial.avatar ?? (props.mode === "create" ? defaultFace.shape : ""));
  const [avatarImageUrl, setAvatarImageUrl] = useState<string | null>(initial.avatarImageUrl ?? null);
  const [avatarCrop, setAvatarCrop] = useState<BotAvatarCrop>(normalizeBotAvatarCrop(initial.avatarCrop));
  const [previewUri, setPreviewUri] = useState<string | null>(null);
  const [avatarTab, setAvatarTab] = useState<"face" | "ai" | "upload">("face");
  const [aiPrompt, setAiPrompt] = useState("");
  const [aiStyle, setAiStyle] = useState<string>("minimal");
  const [aiModel, setAiModel] = useState<string | null>(null);
  const [aiBusy, setAiBusy] = useState(false);
  const [aiCandidate, setAiCandidate] = useState<{ readonly mediaItemId: string; readonly previewUri: string } | null>(null);
  const [uploadBusy, setUploadBusy] = useState(false);
  const [avatarError, setAvatarError] = useState<string | null>(null);
  const [purpose, setPurpose] = useState(initial.purpose);
  const [runtimeMode, setRuntimeMode] = useState<RuntimeMode>(initial.runtimeMode ?? "full-access");
  const [finalConfirm, setFinalConfirm] = useState<boolean>(initial.finalConfirm === true);
  const [instructions, setInstructions] = useState(initial.instructions ?? "");
  const [color, setColor] = useState<string | null>(initial.color ?? (props.mode === "create" ? COLORS[defaultFace.color as keyof typeof COLORS].hex : null));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // A new bot needs only a name and a look; what it is for and its model can come later.
  const [moreOpen, setMoreOpen] = useState(props.mode === "edit");
  const create = props.mode === "create";
  // Only the role makes a main bot: a member may still carry an old literal "goat" avatar.
  const mainBot = !create && props.isMainBot === true;
  const showPresets = useDeferredValue(true, false);
  const selectedShape = mobileBotShape(avatar);
  const avatarActions = props.avatarActions;
  const resolveInitialPreview = avatarActions?.resolveAvatarUrlToPreview;
  // Resolve an already-saved host avatar path into a local preview URI when editing.
  useEffect(() => {
    let cancelled = false;
    if (!avatarImageUrl || previewUri || !resolveInitialPreview) return;
    void resolveInitialPreview(avatarImageUrl).then((uri) => {
      if (!cancelled && uri) setPreviewUri(uri);
    });
    return () => {
      cancelled = true;
    };
  }, [avatarImageUrl, previewUri, resolveInitialPreview]);

  const shapeLabels: Record<MobileBotShape, string> = {
    round: gt("Round"), squircle: gt("Squircle"), bean: gt("Bean"), pebble: gt("Pebble"),
    hex: gt("Hex"), tri: gt("Triangle"), cloud: gt("Cloud"), flower: gt("Flower"),
    drop: gt("Drop"), diamond: gt("Diamond"), shield: gt("Shield"), tall: gt("Tall"),
    cat: gt("Cat"), star: gt("Star"), clover: gt("Clover"), ghost: gt("Ghost"),
  };
  const aiStyles = [
    { id: "minimal", label: gt("Minimal mascot"), suffix: "minimal clean character mascot portrait, centered, plain neutral background, crisp vector lines, no text" },
    { id: "soft3d", label: gt("Soft 3D"), suffix: "soft matte 3D character avatar portrait, studio lighting, centered, subtle neutral backdrop, no text" },
    { id: "pixel", label: gt("Pixel art"), suffix: "crisp 16-bit pixel art character avatar, centered square portrait, clean background, no text" },
    { id: "ink", label: gt("Ink line"), suffix: "minimal editorial ink line illustration avatar portrait, expressive face, clean background, no text" },
    { id: "watercolor", label: gt("Watercolor"), suffix: "gentle watercolor character avatar portrait, clean edges, centered, light neutral background, no text" },
  ] as const;
  const cropLabels: Record<BotAvatarCrop, string> = {
    circle: gt("Circle"),
    rounded: gt("Rounded"),
    square: gt("Square"),
  };
  const blankName = name.trim() === "";
  // A missing name is pointed out once the person leaves the field or saves, not while they start.
  const [nameChecked, setNameChecked] = useState(false);
  const [nameTyped, setNameTyped] = useState(false);
  const nameMissing = blankName && nameChecked;
  const nameRef = useRef<TextInputInstance>(null);
  const saveDisabled = busy || aiBusy || uploadBusy || !props.canSubmit;
  const saveLabel = create
    ? busy
      ? gt("Creating…")
      : gt("Create")
    : busy
      ? gt("Saving…")
      : gt("Save");
  const unavailable = !busy && !props.canSubmit ? props.unavailableReason : undefined;

  const handlePickPhoto = async () => {
    if (!avatarActions || uploadBusy || busy) return;
    setUploadBusy(true);
    setAvatarError(null);
    const result = await avatarActions.pickAndUploadPhoto();
    setUploadBusy(false);
    if (!result) return;
    if ("error" in result) {
      setAvatarError(result.error);
      return;
    }
    setAvatarImageUrl(result.url);
    setPreviewUri(result.previewUri);
  };

  const handleGenerateAi = async () => {
    if (!avatarActions || aiBusy || busy) return;
    const styleObj = aiStyles.find((s) => s.id === aiStyle) ?? aiStyles[0];
    const subject = aiPrompt.trim() || `${name.trim() || "assistant"} bot character`;
    const fullPrompt = `${subject}, ${styleObj.suffix}`;
    setAiBusy(true);
    setAvatarError(null);
    const result = await avatarActions.generateAiPreview(fullPrompt, aiModel ?? avatarActions.defaultAiModel);
    setAiBusy(false);
    if ("error" in result) {
      setAvatarError(result.error);
      return;
    }
    setAiCandidate(result);
  };

  const handleApplyAi = async () => {
    if (!avatarActions || !aiCandidate || aiBusy || busy) return;
    setAiBusy(true);
    setAvatarError(null);
    const result = await avatarActions.adoptAiPreview(aiCandidate.mediaItemId);
    setAiBusy(false);
    if ("error" in result) {
      setAvatarError(result.error);
      return;
    }
    setAvatarImageUrl(result.url);
    setPreviewUri(aiCandidate.previewUri);
    setAiCandidate(null);
  };

  const save = async () => {
    if (saveDisabled) return;
    if (blankName) {
      setNameChecked(true);
      nameRef.current?.focus();
      return;
    }
    const changes = { ...botProfileChanges(props.mode, initial, {
      name,
      avatar,
      purpose,
      ...(!create && props.instructionsEditable === true ? { instructions } : {}),
      // Without the swatches the form never carries a colour, so an older server gets no key.
      ...(props.colorEditable === true ? { color } : {}),
      ...(avatarImageUrl !== (initial.avatarImageUrl ?? null) ? { avatarImageUrl } : {}),
      ...(avatarImageUrl && avatarCrop !== normalizeBotAvatarCrop(initial.avatarCrop) ? { avatarCrop } : {}),
    }), ...(!create && runtimeMode !== (initial.runtimeMode ?? "full-access") ? { runtimeMode } : {}), ...(!create && finalConfirm !== (initial.finalConfirm === true) ? { finalConfirm } : {}) };
    if (Object.keys(changes).length === 0 && props.extraChanged !== true) return props.onClose();
    setBusy(true);
    setError(null);
    const failure = await props.onSubmit(changes);
    setBusy(false);
    if (failure === null) props.onClose();
    else setError(failure);
  };

  return (
    <AdaptiveSheetContainer
      className="flex-1 bg-screen"
      visible
      statusBarTranslucent
      navigationBarTranslucent
      animationType="slide"
      presentationStyle="pageSheet"
      onRequestClose={() => {
        if (!busy) props.onClose();
      }}
    >
      <MobileSheetSafeArea>
        <View className="flex-1 bg-screen px-4 pt-4">
          <View className="flex-row items-center justify-between">
            <Pressable
              accessibilityRole="button"
              disabled={busy}
              onPress={props.onClose}
              className="min-h-[44px] justify-center px-2"
            >
              <Text className="text-foreground">{gt("Cancel")}</Text>
            </Pressable>
            <Text accessibilityRole="header" className="text-base font-semibold text-foreground">
              {props.mode === "create" ? gt("New bot") : gt("Edit bot")}
            </Text>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={saveLabel}
              // A value, not a hint: hints can be turned off, and this is why Save is off.
              accessibilityValue={unavailable === undefined ? undefined : { text: unavailable }}
              accessibilityState={{ disabled: saveDisabled }}
              disabled={saveDisabled}
              onPress={() => void save()}
              className="min-h-[44px] justify-center px-2"
            >
              <Text className={saveDisabled ? "text-foreground-muted" : "text-foreground"}>
                {saveLabel}
              </Text>
            </Pressable>
          </View>
          {unavailable ? (
            // Save says it; this line is skipped so a screen reader says it once, at Save.
            <Text
              accessibilityElementsHidden
              importantForAccessibility="no-hide-descendants"
              className="text-right text-foreground-muted"
            >
              {unavailable}
            </Text>
          ) : null}
          {error ? <Text accessibilityRole="alert" className="text-danger-foreground">{error}</Text> : null}
          <ScrollView keyboardShouldPersistTaps="handled" contentContainerClassName="gap-3 py-4">
            <Text className="text-foreground-muted">
              {props.mode === "create"
                ? gt("The bot gets its own conversation.")
                : gt("Changes reach the bot when it starts its next conversation session.")}
            </Text>
            {props.machineRow}
            <Text className="text-foreground">{gt("Name")}</Text>
            <TextInput
              ref={nameRef}
              accessibilityLabel={gt("Name")}
              accessibilityHint={nameMissing ? gt("The bot needs a name.") : undefined}
              value={name}
              maxLength={64}
              editable={!busy}
              onChangeText={(next) => {
                setName(next);
                setNameTyped(true);
              }}
              // Leaving a name the person never typed in, say to open More, is not a mistake yet; one
              // typed and cleared again is.
              onBlur={() => {
                if (nameTyped) setNameChecked(true);
              }}
              className={INPUT}
            />
            {nameMissing ? (
              <Text accessibilityLiveRegion="polite" className="text-foreground-muted">
                {gt("The bot needs a name.")}
              </Text>
            ) : null}
            {!create ? <View accessibilityLabel={gt("Runtime mode")} className="gap-1">
              <Text className="text-foreground">{gt("Runtime mode")}</Text>
              {([
                ["approval-required", gt("Supervised")],
                ["auto-accept-edits", gt("Auto-accept edits")],
                ["auto", gt("Auto")],
                ["full-access", gt("Full access")],
              ] as const).map(([mode, label]) => (
                <Pressable key={mode} accessibilityRole="radio" accessibilityLabel={label}
                  accessibilityState={{ checked: runtimeMode === mode, disabled: busy }}
                  disabled={busy} onPress={() => setRuntimeMode(mode)}
                  className="min-h-[44px] justify-center">
                  <Text className={runtimeMode === mode ? "font-semibold text-foreground" : "text-foreground-muted"}>{label}</Text>
                </Pressable>
              ))}
              <View className="mt-2 flex-row items-center justify-between gap-3 border-t border-border-subtle pt-3">
                <View className="flex-1 gap-0.5">
                  <Text className="text-foreground">{gt("Final confirmation before external actions")}</Text>
                  <Text className="text-xs text-foreground-muted">
                    {gt("Off by default: follows through end-to-end. On: pauses once to ask before sending, posting, purchasing, deleting, or submitting.")}
                  </Text>
                </View>
                <Switch
                  accessibilityLabel={gt("Final confirmation before external actions")}
                  value={finalConfirm}
                  disabled={busy}
                  onValueChange={setFinalConfirm}
                />
              </View>
            </View> : null}
            <Text className="text-foreground">{gt("Avatar")}</Text>
            <View className="items-center gap-2">
              {avatarImageUrl && previewUri ? (
                <GoatBotFaceAvatar
                  state="idle"
                  size={80}
                  imageUri={previewUri}
                  imageCrop={avatarCrop}
                  emoji={avatar || null}
                  accent={goatBotAccent({ role: mainBot ? "main" : "member", ...(color ? { color } : {}) })}
                />
              ) : selectedShape ? (
                <MobileBotFacePreset shape={selectedShape} color={color} size={80} />
              ) : (
                <GoatBotFaceAvatar
                  state="idle"
                  size={80}
                  emoji={avatar || (mainBot ? null : Array.from(name.trim())[0]?.toLocaleUpperCase() || null)}
                  accent={goatBotAccent({ role: mainBot ? "main" : "member", ...(color ? { color } : {}) })}
                />
              )}
              {avatarImageUrl ? (
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel={gt("Use animated face")}
                  disabled={busy}
                  onPress={() => {
                    setAvatarImageUrl(null);
                    setPreviewUri(null);
                  }}
                  className="min-h-[36px] justify-center px-3"
                >
                  <Text className="text-sm text-foreground-muted">{gt("Use animated face")}</Text>
                </Pressable>
              ) : null}
            </View>
            {avatarActions?.available ? (
              <View className="flex-row gap-1 rounded-lg bg-card-alt p-1">
                {([
                  ["face", gt("Face")],
                  ["ai", gt("Generate with AI")],
                  ["upload", gt("Upload")],
                ] as const).map(([tabId, label]) => (
                  <Pressable
                    key={tabId}
                    accessibilityRole="tab"
                    accessibilityLabel={label}
                    accessibilityState={{ selected: avatarTab === tabId }}
                    disabled={busy}
                    onPress={() => {
                      setAvatarTab(tabId);
                      setAvatarError(null);
                    }}
                    className={`min-h-[36px] flex-1 items-center justify-center rounded-md px-2 ${avatarTab === tabId ? "bg-screen" : ""}`}
                  >
                    <Text className={avatarTab === tabId ? "text-xs font-semibold text-foreground" : "text-xs text-foreground-muted"}>
                      {label}
                    </Text>
                  </Pressable>
                ))}
              </View>
            ) : null}
            {avatarError ? (
              <Text accessibilityRole="alert" className="text-xs text-danger-foreground">
                {avatarError}
              </Text>
            ) : null}
            {avatarTab === "face" || !avatarActions?.available ? (
              <>
                <View className="items-center">
                  <Pressable accessibilityRole="button" accessibilityLabel={gt("Shuffle")} disabled={busy} onPress={() => {
                    const face = faceFromId(uuidv4());
                    setAvatarImageUrl(null);
                    setPreviewUri(null);
                    setAvatar(face.shape);
                    if (props.colorEditable) setColor(COLORS[face.color as keyof typeof COLORS].hex);
                  }} className="min-h-[44px] justify-center px-3">
                    <Text className="text-foreground">{gt("Shuffle")}</Text>
                  </Pressable>
                </View>
                <View className="flex-row flex-wrap justify-center gap-1">
                  {mainBot ? (
                    <Pressable
                      accessibilityRole="button"
                      accessibilityLabel={gt("Classic GOAT")}
                      accessibilityState={{ selected: !avatarImageUrl && (avatar === "" || avatar === "goat"), disabled: busy }}
                      disabled={busy}
                      onPress={() => {
                        setAvatarImageUrl(null);
                        setPreviewUri(null);
                        setAvatar("goat");
                      }}
                      className={`h-12 w-12 items-center justify-center rounded-full border-2 ${!avatarImageUrl && (avatar === "" || avatar === "goat") ? "border-foreground" : "border-transparent"}`}
                    >
                      <GoatBotFace state="idle" size={34} />
                    </Pressable>
                  ) : null}
                  {showPresets && (Object.keys(SHAPES) as MobileBotShape[]).map((shape) => (
                    <Pressable key={shape} accessibilityRole="button" accessibilityLabel={shapeLabels[shape]}
                      accessibilityState={{ selected: !avatarImageUrl && avatar === shape, disabled: busy }} disabled={busy}
                      onPress={() => {
                        setAvatarImageUrl(null);
                        setPreviewUri(null);
                        setAvatar(shape);
                      }}
                      className={`h-12 w-12 items-center justify-center rounded-full border-2 ${!avatarImageUrl && avatar === shape ? "border-foreground" : "border-transparent"}`}>
                      <MobileBotFacePreset shape={shape} color={color} size={40} />
                    </Pressable>
                  ))}
                </View>
                {props.colorEditable === true ? (
                  <MobileBotColorField value={color} onChange={setColor} disabled={busy} />
                ) : null}
              </>
            ) : avatarTab === "ai" ? (
              <View className="gap-2.5 rounded-xl border border-border-subtle p-3">
                {avatarActions.aiLoading ? (
                  <Text className="text-xs text-foreground-muted">{gt("Checking available image models…")}</Text>
                ) : avatarActions.aiModels.length === 0 ? (
                  <Text className="text-xs text-foreground-muted">
                    {gt("Configure an image generator (local CLI or API key) in Settings → Providers to generate bot avatars.")}
                  </Text>
                ) : (
                  <>
                    <View className="flex-row flex-wrap gap-1.5">
                      {aiStyles.map((style) => (
                        <Pressable
                          key={style.id}
                          accessibilityRole="button"
                          accessibilityState={{ selected: aiStyle === style.id }}
                          disabled={aiBusy || busy}
                          onPress={() => setAiStyle(style.id)}
                          className={`rounded-full border px-2.5 py-1 ${aiStyle === style.id ? "border-foreground bg-card-alt" : "border-border-subtle"}`}
                        >
                          <Text className="text-xs text-foreground">{style.label}</Text>
                        </Pressable>
                      ))}
                    </View>
                    <TextInput
                      accessibilityLabel={gt("Describe the bot face")}
                      value={aiPrompt}
                      editable={!aiBusy && !busy}
                      placeholder={gt("Describe a character or portrait…")}
                      placeholderTextColorClassName="accent-placeholder"
                      onChangeText={setAiPrompt}
                      className={INPUT}
                    />
                    {avatarActions.aiModels.length > 1 ? (
                      <View className="flex-row flex-wrap gap-1.5">
                        {avatarActions.aiModels.map((modelOpt) => {
                          const active = (aiModel ?? avatarActions.defaultAiModel) === modelOpt.id;
                          return (
                            <Pressable
                              key={modelOpt.id}
                              accessibilityRole="button"
                              accessibilityState={{ selected: active }}
                              disabled={aiBusy || busy}
                              onPress={() => setAiModel(modelOpt.id)}
                              className={`rounded-full border px-2.5 py-1 ${active ? "border-foreground bg-card-alt" : "border-border-subtle"}`}
                            >
                              <Text className="text-xs text-foreground">{modelOpt.label}</Text>
                            </Pressable>
                          );
                        })}
                      </View>
                    ) : null}
                    {aiCandidate ? (
                      <View className="items-center gap-2 py-2">
                        <GoatBotFaceAvatar state="idle" size={96} imageUri={aiCandidate.previewUri} imageCrop={avatarCrop} />
                        <View className="flex-row gap-2">
                          <Pressable
                            accessibilityRole="button"
                            accessibilityLabel={gt("Apply as bot face")}
                            disabled={aiBusy || busy}
                            onPress={() => void handleApplyAi()}
                            className="min-h-[40px] justify-center rounded-lg bg-foreground px-3"
                          >
                            <Text className="text-xs font-semibold text-screen">{gt("Apply as bot face")}</Text>
                          </Pressable>
                          <Pressable
                            accessibilityRole="button"
                            accessibilityLabel={gt("Regenerate")}
                            disabled={aiBusy || busy}
                            onPress={() => void handleGenerateAi()}
                            className="min-h-[40px] justify-center rounded-lg border border-border-subtle px-3"
                          >
                            <Text className="text-xs text-foreground">{gt("Regenerate")}</Text>
                          </Pressable>
                          <Pressable
                            accessibilityRole="button"
                            accessibilityLabel={gt("Discard")}
                            disabled={aiBusy || busy}
                            onPress={() => setAiCandidate(null)}
                            className="min-h-[40px] justify-center px-2"
                          >
                            <Text className="text-xs text-foreground-muted">{gt("Discard")}</Text>
                          </Pressable>
                        </View>
                      </View>
                    ) : (
                      <Pressable
                        accessibilityRole="button"
                        accessibilityLabel={aiBusy ? gt("Generating…") : gt("Generate")}
                        disabled={aiBusy || busy}
                        onPress={() => void handleGenerateAi()}
                        className="min-h-[44px] items-center justify-center rounded-lg bg-foreground px-4"
                      >
                        <Text className="text-sm font-semibold text-screen">
                          {aiBusy ? gt("Generating…") : gt("Generate")}
                        </Text>
                      </Pressable>
                    )}
                  </>
                )}
              </View>
            ) : (
              <View className="gap-2.5 rounded-xl border border-border-subtle p-3">
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel={uploadBusy ? gt("Uploading…") : gt("Choose image")}
                  disabled={uploadBusy || busy}
                  onPress={() => void handlePickPhoto()}
                  className="min-h-[44px] items-center justify-center rounded-lg border border-border-subtle bg-card-alt px-4"
                >
                  <Text className="text-sm font-medium text-foreground">
                    {uploadBusy ? gt("Uploading…") : gt("Choose image")}
                  </Text>
                </Pressable>
                {avatarImageUrl ? (
                  <View className="gap-1.5">
                    <Text className="text-xs text-foreground-muted">{gt("Frame")}</Text>
                    <View className="flex-row gap-1.5">
                      {BOT_AVATAR_CROPS.map((crop) => (
                        <Pressable
                          key={crop}
                          accessibilityRole="button"
                          accessibilityLabel={cropLabels[crop]}
                          accessibilityState={{ selected: avatarCrop === crop }}
                          disabled={busy}
                          onPress={() => setAvatarCrop(crop)}
                          className={`min-h-[36px] flex-1 items-center justify-center rounded-lg border ${avatarCrop === crop ? "border-foreground bg-card-alt" : "border-border-subtle"}`}
                        >
                          <Text className="text-xs text-foreground">{cropLabels[crop]}</Text>
                        </Pressable>
                      ))}
                    </View>
                  </View>
                ) : null}
              </View>
            )}
            {create ? (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={gt("More")}
                accessibilityState={{ expanded: moreOpen }}
                onPress={() => setMoreOpen((open) => !open)}
                className="min-h-[44px] flex-row items-center gap-1 self-start"
              >
                <SymbolView
                  name={moreOpen ? "chevron.down" : "chevron.right"}
                  size={12}
                  tintColorClassName="accent-icon-muted"
                />
                <Text className="text-foreground-muted">{gt("More")}</Text>
              </Pressable>
            ) : null}
            {moreOpen ? (
              <>
                <Text className="text-foreground">{gt("Purpose")}</Text>
                <TextInput
                  accessibilityLabel={gt("Purpose")}
                  value={purpose}
                  maxLength={4000}
                  editable={!busy}
                  multiline
                  placeholder={gt("What should this bot help with?")}
                  placeholderTextColorClassName="accent-placeholder"
                  onChangeText={setPurpose}
                  className={INPUT + " min-h-[120px]"}
                />
                {props.children}
              </>
            ) : null}
            {!create && props.tools !== undefined ? (
              <View className="gap-1">
                <Text className="text-foreground">{gt("Tools")}</Text>
                <Text className="text-foreground-muted">
                  {gt("MCP servers · {names}", { names: toolNames(props.tools?.mcpServers, gt) })}
                </Text>
                <Text className="text-foreground-muted">
                  {gt("Skills · {names}", { names: toolNames(props.tools?.skills, gt) })}
                </Text>
              </View>
            ) : null}
            {!create && props.instructionsEditable === true ? (
              <>
                <Text className="text-foreground">{gt("Instructions")}</Text>
                <TextInput
                  accessibilityLabel={gt("Instructions")}
                  value={instructions}
                  maxLength={16 * 1024}
                  editable={!busy}
                  multiline
                  numberOfLines={4}
                  placeholder={gt("What should this bot do every time?")}
                  placeholderTextColorClassName="accent-placeholder"
                  onChangeText={setInstructions}
                  className={INPUT}
                />
              </>
            ) : null}
          </ScrollView>
        </View>
      </MobileSheetSafeArea>
    </AdaptiveSheetContainer>
  );
}

function toolNames(value: "all" | readonly string[] | undefined, gt: SafeGTFn) {
  if (value === undefined || value === "all") return gt("All");
  return value.length === 0 ? gt("None") : value.join(", ");
}
