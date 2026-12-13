import { useRef, useState } from "react";
import { Image, Pressable, ScrollView, TextInput, View, type TextInputInstance } from "react-native";
import { File } from "expo-file-system";
import { useKeyboardState } from "react-native-keyboard-controller";
import Animated, {
  FadeIn,
  ReduceMotion,
  useAnimatedStyle,
  useReducedMotion,
  useSharedValue,
  withSpring,
} from "react-native-reanimated";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import {
  filterConfiguredMediaModels,
  MEDIA_STUDIO_RATIOS,
  mediaStudioOperation,
  mediaStudioRatios,
  resolveMediaStudioModel,
  type MediaStudioReference,
} from "@goat2/client";
import { AppText } from "../../components/ui/AppText";
import { SymbolView } from "../../components/ui/AppSymbol";
import { Menu } from "../../components/ui/Menu";
import { PEN_HTTP_HOST } from "../../connection/penHttpTunnel";
import { useSafeGT } from "../../i18n/safeGT";
import { pickComposerImages } from "../../lib/composerImages";
import { useEnvironmentMediaUri } from "../../lib/environmentMediaUri";
import { MediaRatioGlyph } from "./mediaRatioGlyph";
import { MEDIA_PRESS_SPRING, MEDIA_STUDIO_MOTION } from "./motion";
import { MobileMediaOptionsSheet, type MobileMediaOption } from "./MobileMediaOptionsSheet";
import type { MobileMediaStudioController } from "./useMobileMediaStudio";

function ReferenceChip({
  reference,
  controller,
  index,
}: {
  readonly reference: MediaStudioReference;
  readonly controller: MobileMediaStudioController;
  readonly index: number;
}) {
  const gt = useSafeGT();
  const url = reference.previewUrl?.startsWith("/api/")
    ? `http://${PEN_HTTP_HOST}${reference.previewUrl}`
    : (reference.previewUrl ?? "");
  const { uri } = useEnvironmentMediaUri(controller.environmentId, url);
  return (
    <Animated.View
      entering={FadeIn.duration(140).reduceMotion(ReduceMotion.System)}
      className="flex-row items-center gap-1 rounded-lg border border-border bg-card-alt p-1"
    >
      {uri ? (
        <Image source={{ uri }} className="size-8 rounded-md" />
      ) : (
        <SymbolView name="photo" size={20} tintColorClassName="accent-icon" type="monochrome" />
      )}
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={gt("Remove image")}
        hitSlop={10}
        onPress={() =>
          controller.setDraft((draft) => ({
            ...draft,
            references: draft.references.filter((_, i) => i !== index),
          }))
        }
        className="p-1 active:opacity-70"
      >
        <SymbolView name="xmark" size={12} tintColorClassName="accent-icon" type="monochrome" />
      </Pressable>
    </Animated.View>
  );
}

async function pickPhotos(controller: MobileMediaStudioController, onError: () => void) {
  try {
    const result = await pickComposerImages({ existingCount: controller.draft.references.length });
    if (result.error) onError();
    for (const image of result.images) {
      const bytes = await new File(image.previewUri).bytes();
      if (!(await controller.addReferenceBytes(bytes, image.mimeType, image.previewUri))) onError();
    }
  } catch {
    onError();
  }
}

export function MobileMediaPromptCapsule({
  controller,
  onConnectKey,
  onPickFromLibrary,
}: {
  readonly controller: MobileMediaStudioController;
  readonly onConnectKey: () => void;
  readonly onPickFromLibrary: () => void;
}) {
  const gt = useSafeGT();
  const reduceMotion = useReducedMotion();
  const insets = useSafeAreaInsets();
  // The studio's keyboard-avoiding view lifts the capsule by the whole keyboard, which already
  // covers the One UI navigation bar; the bar's inset on top of that left a gap above the keys.
  const keyboardVisible = useKeyboardState((state) => state.isVisible);
  const bottomPadding = keyboardVisible ? 8 : Math.max(insets.bottom, 8);
  const input = useRef<TextInputInstance>(null);
  const [option, setOption] = useState<MobileMediaOption | null>(null);
  const [hint, setHint] = useState<string | null>(null);
  const generateScale = useSharedValue(1);
  const generateStyle = useAnimatedStyle(() => ({
    transform: [{ scale: generateScale.value }],
  }));

  const { draft } = controller;
  const configuredModels = filterConfiguredMediaModels(
    controller.capabilities.data,
    mediaStudioOperation(draft.mode),
  );
  const model = resolveMediaStudioModel(controller.capabilities.data, draft);
  const canGenerate = Boolean(model?.configured && draft.prompt.trim());
  const availableRatios = mediaStudioRatios(model, MEDIA_STUDIO_RATIOS);
  const ratio =
    draft.aspectRatio && availableRatios.includes(draft.aspectRatio)
      ? draft.aspectRatio
      : availableRatios[0];
  const modeLabel =
    draft.mode === "video" ? gt("Video") : draft.mode === "edit" ? gt("Edit") : gt("Image");

  function generate() {
    setHint(null);
    const result = controller.generate();
    if (!result.ok) {
      if (result.code === "empty_prompt") input.current?.focus();
      else if (result.code === "needs_source") setHint(gt("Pick an image"));
      else if (result.code === "no_model") setHint(gt("No enabled models"));
      else if (result.code === "too_many_references") setHint(gt("Too many reference images"));
      else setHint(gt("Generation failed"));
    }
  }

  function pill(label: string, target: MobileMediaOption, glyph?: string) {
    return (
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={label}
        onPress={() => setOption(target)}
        className="flex-row items-center gap-1 rounded-full border border-border bg-card-alt px-2.5 py-2 active:opacity-70"
      >
        {glyph ? <MediaRatioGlyph ratio={glyph} /> : null}
        <AppText numberOfLines={1} className="font-sans text-xs text-foreground">
          {label}
        </AppText>
      </Pressable>
    );
  }

  return (
    <View style={{ paddingBottom: bottomPadding }} className="px-3 pt-2">
      <View className="overflow-hidden rounded-[14px] border border-border bg-card p-2">
        <View pointerEvents="none" className="absolute left-2 right-2 top-0 h-px bg-card-alt" />
        <View className="flex-row flex-wrap items-center gap-1">
          {draft.references.map((reference, index) => (
            <ReferenceChip
              key={`${reference.path}-${index}`}
              reference={reference}
              index={index}
              controller={controller}
            />
          ))}
          <Menu
            actions={[
              { id: "library", title: gt("Library"), image: "photo.on.rectangle" },
              { id: "photos", title: gt("Photos"), image: "photo" },
            ]}
            onPressAction={({ nativeEvent }) => {
              if (nativeEvent.event === "library") onPickFromLibrary();
              else if (nativeEvent.event === "photos")
                void pickPhotos(controller, () => setHint(gt("Could not add image")));
            }}
          >
            <Pressable
              accessibilityLabel={gt("Add image")}
              accessibilityRole="button"
              className="size-10 items-center justify-center rounded-full active:opacity-70"
            >
              <SymbolView name="plus" size={20} tintColorClassName="accent-icon" type="monochrome" />
            </Pressable>
          </Menu>
          <TextInput
            ref={input}
            multiline
            value={draft.prompt}
            onChangeText={(prompt) => {
              setHint(null);
              controller.setDraft((previous) => ({ ...previous, prompt }));
            }}
            placeholder={gt("Describe…")}
            accessibilityLabel={gt("Prompt")}
            className="min-w-[120px] flex-1 font-sans text-base text-foreground"
          />
        </View>
        {hint ? (
          <Animated.View entering={FadeIn.duration(140).reduceMotion(ReduceMotion.System)}>
            <AppText className="px-2 py-1 font-sans text-xs text-foreground-muted">{hint}</AppText>
          </Animated.View>
        ) : null}
        <View className="flex-row items-center gap-2">
          <ScrollView
            horizontal
            showsHorizontalScrollIndicator={false}
            contentContainerClassName="items-center gap-1"
          >
            {pill(modeLabel, "mode")}
            {configuredModels.length === 0 ? (
              <Pressable
                accessibilityRole="button"
                onPress={onConnectKey}
                className="rounded-full border border-border bg-card-alt px-2.5 py-2 active:opacity-70"
              >
                <AppText className="font-sans text-xs text-foreground">{gt("Connect key")}</AppText>
              </Pressable>
            ) : !model?.configured ? (
              pill(gt("Choose model"), "model")
            ) : (
              <>
                {pill(model.displayName, "model")}
                {ratio ? pill(ratio, "ratio", ratio) : null}
                {model.resolutions.length
                  ? pill(
                      draft.resolution && model.resolutions.includes(draft.resolution)
                        ? draft.resolution
                        : model.resolutions[0]!,
                      "resolution",
                    )
                  : null}
                {draft.mode === "video"
                  ? model.durationsSeconds.length
                    ? pill(
                        gt("{seconds}s", {
                          seconds:
                            draft.durationSeconds &&
                            model.durationsSeconds.includes(draft.durationSeconds)
                              ? draft.durationSeconds
                              : model.durationsSeconds[0]!,
                        }),
                        "duration",
                      )
                    : null
                  : pill(gt("×{count}", { count: draft.count }), "count")}
              </>
            )}
          </ScrollView>
          <Animated.View style={generateStyle}>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Generate")}
              accessibilityState={{ disabled: !canGenerate }}
              disabled={!canGenerate}
              onPress={generate}
              onPressIn={() => {
                if (!reduceMotion && canGenerate) {
                  generateScale.set(
                    withSpring(MEDIA_STUDIO_MOTION.buttonPressScale, MEDIA_PRESS_SPRING),
                  );
                }
              }}
              onPressOut={() => {
                if (!reduceMotion) {
                  generateScale.set(withSpring(1, MEDIA_PRESS_SPRING));
                }
              }}
              className="size-10 items-center justify-center rounded-full bg-primary disabled:opacity-50"
            >
              <SymbolView
                name="arrow.up"
                size={20}
                tintColorClassName="accent-icon-inverse"
                type="monochrome"
              />
            </Pressable>
          </Animated.View>
        </View>
      </View>
      {option ? (
        <MobileMediaOptionsSheet
          controller={controller}
          option={option}
          onClose={() => setOption(null)}
        />
      ) : null}
    </View>
  );
}
