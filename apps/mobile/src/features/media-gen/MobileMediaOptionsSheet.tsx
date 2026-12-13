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
import { SymbolView } from "../../components/ui/AppSymbol";
import { Sheet } from "../../components/ui/Sheet";
import { useSafeGT } from "../../i18n/safeGT";
import { formatMobileRatioDescriptor } from "./displayFormat";
import { MediaRatioGlyph } from "./mediaRatioGlyph";
import type { MobileMediaStudioController } from "./useMobileMediaStudio";

export type MobileMediaOption = "mode" | "model" | "ratio" | "resolution" | "count" | "duration";

function routeGroupTitle(gt: ReturnType<typeof useSafeGT>, kind: MediaRouteKind): string {
  if (kind === "byos_cli") return gt("Subscription CLI");
  return gt("API key");
}

function routeShortLabel(gt: ReturnType<typeof useSafeGT>, kind: MediaRouteKind): string {
  if (kind === "byos_cli") return gt("CLI");
  return gt("API");
}

export function MobileMediaOptionsSheet({
  controller,
  option,
  onClose,
}: {
  readonly controller: MobileMediaStudioController;
  readonly option: MobileMediaOption;
  readonly onClose: () => void;
}) {
  const gt = useSafeGT();
  const { draft } = controller;
  const model = resolveMediaStudioModel(controller.capabilities.data, draft);
  const titles = {
    mode: gt("Mode"),
    model: gt("Model"),
    ratio: gt("Ratio"),
    resolution: gt("Resolution"),
    count: gt("Count"),
    duration: gt("Duration"),
  };
  const modes = { image: gt("Image"), video: gt("Video"), edit: gt("Edit") };

  if (option === "model") {
    const configured = filterConfiguredMediaModels(
      controller.capabilities.data,
      mediaStudioOperation(draft.mode),
    );
    const groups = groupMediaModelsByRoute(configured);
    const activeKey = model ? mediaModelKey(model) : null;
    return (
      <Sheet title={titles.model} onClose={onClose}>
        <ScrollView contentInsetAdjustmentBehavior="automatic" contentContainerClassName="gap-3 p-4">
          {groups.length === 0 ? (
            <AppText className="font-sans text-sm text-foreground-muted">{gt("No enabled models")}</AppText>
          ) : (
            groups.map((group) => (
              <View key={group.routeKind} className="gap-2">
                <AppText className="px-1 font-sans text-xs text-foreground-muted">
                  {routeGroupTitle(gt, group.routeKind)}
                </AppText>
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
                      className={
                        selected
                          ? "flex-row items-center justify-between rounded-xl border border-foreground bg-card-alt p-3 active:opacity-70"
                          : "flex-row items-center justify-between rounded-xl border border-border bg-card-alt p-3 active:opacity-70"
                      }
                    >
                      <AppText className="font-sans text-sm text-foreground">{m.displayName}</AppText>
                      <View className="flex-row items-center gap-2">
                        <AppText className="font-sans text-xs text-foreground-muted">
                          {routeShortLabel(gt, mediaModelRouteKind(m))}
                        </AppText>
                        {selected ? (
                          <SymbolView name="checkmark" size={14} tintColorClassName="accent-icon" />
                        ) : null}
                      </View>
                    </Pressable>
                  );
                })}
              </View>
            ))
          )}
        </ScrollView>
      </Sheet>
    );
  }

  const ratios = mediaStudioRatios(model, MEDIA_STUDIO_RATIOS);
  const resolutions = model?.resolutions ?? [];
  const durations = model?.durationsSeconds ?? [];
  const activeValue =
    option === "mode"
      ? draft.mode
      : option === "ratio"
        ? (draft.aspectRatio && ratios.includes(draft.aspectRatio) ? draft.aspectRatio : ratios[0]) ?? ""
        : option === "resolution"
          ? (draft.resolution && resolutions.includes(draft.resolution)
              ? draft.resolution
              : resolutions[0]) ?? ""
          : option === "duration"
            ? String(
                draft.durationSeconds && durations.includes(draft.durationSeconds)
                  ? draft.durationSeconds
                  : (durations[0] ?? ""),
              )
            : String(draft.count);

  const choices =
    option === "mode"
      ? MEDIA_STUDIO_MODES.map((value) => ({ value, label: modes[value], subtitle: null as string | null }))
      : option === "ratio"
        ? ratios.map((value) => ({
            value,
            label: value,
            subtitle: formatMobileRatioDescriptor(value, gt),
          }))
        : option === "resolution"
          ? resolutions.map((value) => ({ value, label: value, subtitle: null as string | null }))
          : option === "duration"
            ? durations.map((value) => ({
                value: String(value),
                label: gt("{seconds}s", { seconds: value }),
                subtitle: null as string | null,
              }))
            : Array.from({ length: MEDIA_STUDIO_MAX_COUNT }, (_, i) => ({
                value: String(i + 1),
                label: gt("×{count}", { count: i + 1 }),
                subtitle: null as string | null,
              }));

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
      <ScrollView
        contentInsetAdjustmentBehavior="automatic"
        contentContainerClassName={option === "ratio" ? "flex-row flex-wrap gap-2 p-4" : "gap-2 p-4"}
      >
        {choices.map((choice) => {
          const selected = choice.value === activeValue;
          return (
            <Pressable
              key={choice.value}
              accessibilityRole="button"
              accessibilityLabel={option === "ratio" ? choice.value : choice.label}
              accessibilityHint={choice.subtitle ?? undefined}
              accessibilityState={{ selected }}
              onPress={() => select(choice.value)}
              className={
                selected
                  ? "flex-row items-center justify-between gap-2.5 rounded-xl border border-foreground bg-card-alt p-3 active:opacity-70"
                  : "flex-row items-center justify-between gap-2.5 rounded-xl border border-border bg-card-alt p-3 active:opacity-70"
              }
            >
              <View className="flex-row items-center gap-2.5">
                {option === "ratio" ? <MediaRatioGlyph ratio={choice.value} /> : null}
                <View>
                  <AppText className="font-sans text-sm text-foreground">{choice.label}</AppText>
                  {choice.subtitle ? (
                    <AppText className="font-sans text-xs text-foreground-muted">{choice.subtitle}</AppText>
                  ) : null}
                </View>
              </View>
              {selected && option !== "ratio" ? (
                <SymbolView name="checkmark" size={14} tintColorClassName="accent-icon" />
              ) : null}
            </Pressable>
          );
        })}
      </ScrollView>
    </Sheet>
  );
}
