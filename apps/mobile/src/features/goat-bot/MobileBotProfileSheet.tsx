import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import type { BotProfile, RuntimeMode } from "@goat2/contracts";
import { COLORS, faceFromId, SHAPES } from "@goat2/bot-face/shapes";
import { botProfileChanges, type BotProfileValues } from "@goat2/client-runtime/state/channels";
import { useRef, useState, type ReactNode } from "react";
import { SymbolView } from "../../components/ui/AppSymbol";
import { MobileBotColorField } from "./MobileBotColorField";
import { MobileSheetSafeArea } from "./MobileSheetSafeArea";
import { MobileBotFacePreset, mobileBotShape, type MobileBotShape } from "./MobileBotFacePreset";
import { GoatBotFaceAvatar } from "./GoatBotFace";
import { goatBotAccent } from "@goat2/client-runtime/goatBot";
import { uuidv4 } from "../../lib/uuid";
import {
  Modal,
  Pressable,
  ScrollView,
  Switch,
  Text,
  TextInput,
  type TextInputInstance,
  View,
} from "react-native";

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
}) {
  const gt = useSafeGT();
  const [name, setName] = useState(props.draftName ?? props.initial.name);
  const [defaultFace] = useState(() => faceFromId(uuidv4()));
  const [avatar, setAvatar] = useState(props.initial.avatar ?? (props.mode === "create" ? defaultFace.shape : ""));
  const [purpose, setPurpose] = useState(props.initial.purpose);
  const [runtimeMode, setRuntimeMode] = useState<RuntimeMode>(props.initial.runtimeMode ?? "full-access");
  const [finalConfirm, setFinalConfirm] = useState<boolean>(props.initial.finalConfirm === true);
  const [instructions, setInstructions] = useState(props.initial.instructions ?? "");
  const [color, setColor] = useState<string | null>(props.initial.color ?? (props.mode === "create" ? COLORS[defaultFace.color as keyof typeof COLORS].hex : null));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // A new bot needs only a name and a look; what it is for and its model can come later.
  const [moreOpen, setMoreOpen] = useState(props.mode === "edit");
  const create = props.mode === "create";
  // Only the role makes a main bot: a member may still carry an old literal "goat" avatar.
  const mainBot = !create && props.isMainBot === true;
  const selectedShape = mobileBotShape(avatar);
  const shapeLabels: Record<MobileBotShape, string> = {
    round: gt("Round"), squircle: gt("Squircle"), bean: gt("Bean"), pebble: gt("Pebble"),
    hex: gt("Hex"), tri: gt("Triangle"), cloud: gt("Cloud"), flower: gt("Flower"),
    drop: gt("Drop"), diamond: gt("Diamond"), shield: gt("Shield"), tall: gt("Tall"),
  };
  const blankName = name.trim() === "";
  // A missing name is pointed out once the person leaves the field or saves, not while they start.
  const [nameChecked, setNameChecked] = useState(false);
  const [nameTyped, setNameTyped] = useState(false);
  const nameMissing = blankName && nameChecked;
  const nameRef = useRef<TextInputInstance>(null);
  const saveDisabled = busy || !props.canSubmit;
  const saveLabel = create
    ? busy
      ? gt("Creating…")
      : gt("Create")
    : busy
      ? gt("Saving…")
      : gt("Save");
  const unavailable = !busy && !props.canSubmit ? props.unavailableReason : undefined;

  const save = async () => {
    if (saveDisabled) return;
    if (blankName) {
      setNameChecked(true);
      nameRef.current?.focus();
      return;
    }
    const changes = { ...botProfileChanges(props.mode, props.initial, {
      name,
      avatar: mainBot ? (props.initial.avatar ?? "") : avatar,
      purpose,
      ...(!create && props.instructionsEditable === true ? { instructions } : {}),
      // Without the swatches the form never carries a colour, so an older server gets no key.
      ...(props.colorEditable === true ? { color } : {}),
    }), ...(!create && runtimeMode !== (props.initial.runtimeMode ?? "full-access") ? { runtimeMode } : {}), ...(!create && finalConfirm !== (props.initial.finalConfirm === true) ? { finalConfirm } : {}) };
    if (Object.keys(changes).length === 0 && props.extraChanged !== true) return props.onClose();
    setBusy(true);
    setError(null);
    const failure = await props.onSubmit(changes);
    setBusy(false);
    if (failure === null) props.onClose();
    else setError(failure);
  };

  return (
    <Modal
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
            {!mainBot ? <>
            <Text className="text-foreground">{gt("Avatar")}</Text>
            <View className="items-center gap-2">
              {selectedShape ? <MobileBotFacePreset shape={selectedShape} color={color} size={80} /> : (
                <GoatBotFaceAvatar state="idle" size={80} emoji={avatar || Array.from(name.trim())[0]?.toLocaleUpperCase() || null}
                  accent={goatBotAccent({ role: "member", ...(color ? { color } : {}) })} />
              )}
              <Pressable accessibilityRole="button" accessibilityLabel={gt("Shuffle")} disabled={busy} onPress={() => {
                const face = faceFromId(uuidv4());
                setAvatar(face.shape);
                if (props.colorEditable) setColor(COLORS[face.color as keyof typeof COLORS].hex);
              }} className="min-h-[44px] justify-center px-3">
                <Text className="text-foreground">{gt("Shuffle")}</Text>
              </Pressable>
            </View>
            <View className="flex-row flex-wrap justify-center gap-1">
              {(Object.keys(SHAPES) as MobileBotShape[]).map((shape) => (
                <Pressable key={shape} accessibilityRole="button" accessibilityLabel={shapeLabels[shape]}
                  accessibilityState={{ selected: avatar === shape, disabled: busy }} disabled={busy}
                  onPress={() => setAvatar(shape)}
                  className={`h-12 w-12 items-center justify-center rounded-full border-2 ${avatar === shape ? "border-foreground" : "border-transparent"}`}>
                  <MobileBotFacePreset shape={shape} color={color} size={40} />
                </Pressable>
              ))}
            </View>
            {props.colorEditable === true ? (
              <MobileBotColorField value={color} onChange={setColor} disabled={busy} />
            ) : null}
            </> : null}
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
    </Modal>
  );
}

function toolNames(value: "all" | readonly string[] | undefined, gt: SafeGTFn) {
  if (value === undefined || value === "all") return gt("All");
  return value.length === 0 ? gt("None") : value.join(", ");
}
