import { ScrollView, Pressable, View } from "react-native";
import {
  MEDIA_STUDIO_MAX_COUNT,
  MEDIA_STUDIO_MODES,
  MEDIA_STUDIO_RATIOS,
  filterConfiguredMediaModels,
  groupMediaModelsByRoute,
  mediaModelKey,
  mediaModelRouteKind,
  mediaStudioOperation,
  mediaStudioRatios,
  resolveMediaStudioModel,
  withMediaStudioMode,
  type MediaRouteKind,
} from "@goat2/client";
import { AppText } from "../../components/ui/AppText";
import { Sheet } from "../../components/ui/Sheet";
import { useSafeGT } from "../../i18n/safeGT";
import { MediaRatioGlyph } from "./mediaRatioGlyph";
import type { MobileMediaStudioController } from "./useMobileMediaStudio";

export type MobileMediaOption = "mode" | "model" | "ratio" | "resolution" | "count" | "duration";

function routeGroupTitle(gt: ReturnType<typeof useSafeGT>, kind: MediaRouteKind): string {
  if (kind === "byos_cli") return gt("Subscription CLI");
  if (kind === "opencodex") return gt("OpenCodex");
  return gt("API key");
}

function routeShortLabel(gt: ReturnType<typeof useSafeGT>, kind: MediaRouteKind): string {
  if (kind === "byos_cli") return gt("CLI");
  if (kind === "opencodex") return gt("Local");
  return gt("API");
}

export function MobileMediaOptionsSheet({ controller, option, onClose }: { readonly controller: MobileMediaStudioController; readonly option: MobileMediaOption; readonly onClose: () => void }) {
  const gt = useSafeGT();
  const { draft } = controller;
  const model = resolveMediaStudioModel(controller.capabilities.data, draft);
  const titles = { mode: gt("Mode"), model: gt("Model"), ratio: gt("Ratio"), resolution: gt("Resolution"), count: gt("Count"), duration: gt("Duration") };
  const modes = { image: gt("Image"), video: gt("Video"), edit: gt("Edit") };

  if (option === "model") {
    const configured = filterConfiguredMediaModels(controller.capabilities.data, mediaStudioOperation(draft.mode));
    const groups = groupMediaModelsByRoute(configured);
    const activeKey = model ? mediaModelKey(model) : null;
    return (
      <Sheet title={titles.model} onClose={onClose}>
        <ScrollView contentContainerClassName="gap-3 p-4">
          {groups.length === 0 ? (
            <AppText className="font-sans text-sm text-foreground-muted">{gt("No enabled models")}</AppText>
          ) : groups.map((group) => (
            <View key={group.routeKind} className="gap-2">
              <AppText className="px-1 font-sans text-xs text-foreground-muted">{routeGroupTitle(gt, group.routeKind)}</AppText>
              {group.models.map((m) => {
                const key = mediaModelKey(m);
                const selected = key === activeKey;
                return (
                  <Pressable
                    key={key}
                    accessibilityRole="button"
                    accessibilityLabel={m.displayName}
                    accessibilityState={{ selected }}
                    onPress={() => {
                      controller.setDraft((previous) => ({
                        ...previous,
                        provider: m.provider,
                        modelId: m.modelId,
                        resolution: null,
                        durationSeconds: null,
                      }));
                      onClose();
                    }}
                    className={selected
                      ? "flex-row items-center justify-between rounded-xl border border-foreground bg-card-alt p-3 active:opacity-70"
                      : "flex-row items-center justify-between rounded-xl border border-border bg-card-alt p-3 active:opacity-70"}
                  >
                    <AppText className="font-sans text-sm text-foreground">{m.displayName}</AppText>
                    <AppText className="font-sans text-xs text-foreground-muted">{routeShortLabel(gt, mediaModelRouteKind(m))}</AppText>
                  </Pressable>
                );
              })}
            </View>
          ))}
        </ScrollView>
      </Sheet>
    );
  }

  const choices = option === "mode" ? MEDIA_STUDIO_MODES.map((value) => ({ value, label: modes[value] }))
    : option === "ratio" ? mediaStudioRatios(model, MEDIA_STUDIO_RATIOS).map((value) => ({ value, label: value }))
    : option === "resolution" ? (model?.resolutions ?? []).map((value) => ({ value, label: value }))
    : option === "duration" ? (model?.durationsSeconds ?? []).map((value) => ({ value: String(value), label: `${value}s` }))
    : Array.from({ length: MEDIA_STUDIO_MAX_COUNT }, (_, i) => ({ value: String(i + 1), label: String(i + 1) }));

  function select(value: string) {
    controller.setDraft((previous) => {
      if (option === "mode") return withMediaStudioMode(previous, value as typeof previous.mode);
      if (option === "ratio") return { ...previous, aspectRatio: value };
      if (option === "resolution") return { ...previous, resolution: value };
      if (option === "duration") return { ...previous, durationSeconds: Number(value) };
      return { ...previous, count: Number(value) };
    });
    onClose();
  }

  return (
    <Sheet title={titles[option]} onClose={onClose}>
      <ScrollView contentContainerClassName={option === "ratio" ? "flex-row flex-wrap gap-2 p-4" : "gap-2 p-4"}>
        {choices.map((choice) => (
          <Pressable key={choice.value} accessibilityRole="button" accessibilityLabel={choice.label} onPress={() => select(choice.value)} className="flex-row items-center gap-3 rounded-xl border border-border bg-card-alt p-3 active:opacity-70">
            {option === "ratio" ? <MediaRatioGlyph ratio={choice.value} /> : null}
            <AppText className="font-sans text-sm text-foreground">{choice.label}</AppText>
          </Pressable>
        ))}
      </ScrollView>
    </Sheet>
  );
}
