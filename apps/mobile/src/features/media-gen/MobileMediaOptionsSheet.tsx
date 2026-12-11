import { ScrollView, Pressable, View } from "react-native";
import { MEDIA_STUDIO_MAX_COUNT, MEDIA_STUDIO_MODES, MEDIA_STUDIO_RATIOS, filterMediaModels, mediaStudioOperation, mediaStudioRatios, resolveMediaStudioModel, withMediaStudioMode } from "@goat2/client";
import { AppText } from "../../components/ui/AppText";
import { Sheet } from "../../components/ui/Sheet";
import { useSafeGT } from "../../i18n/safeGT";
import { MediaRatioGlyph } from "./mediaRatioGlyph";
import type { MobileMediaStudioController } from "./useMobileMediaStudio";

export type MobileMediaOption = "mode" | "model" | "ratio" | "resolution" | "count" | "duration";

export function MobileMediaOptionsSheet({ controller, option, onClose }: { readonly controller: MobileMediaStudioController; readonly option: MobileMediaOption; readonly onClose: () => void }) {
  const gt = useSafeGT();
  const { draft } = controller;
  const model = resolveMediaStudioModel(controller.capabilities.data, draft);
  const titles = { mode: gt("Mode"), model: gt("Model"), ratio: gt("Ratio"), resolution: gt("Resolution"), count: gt("Count"), duration: gt("Duration") };
  const modes = { image: gt("Image"), video: gt("Video"), edit: gt("Edit") };
  const choices = option === "mode" ? MEDIA_STUDIO_MODES.map(value => ({ value, label: modes[value], detail: "" }))
    : option === "model" ? filterMediaModels(controller.capabilities.data, mediaStudioOperation(draft.mode)).map(m => ({ value: m.modelId, label: m.displayName, detail: m.configured ? gt("Connected") : gt("Not connected") }))
    : option === "ratio" ? mediaStudioRatios(model, MEDIA_STUDIO_RATIOS).map(value => ({ value, label: value, detail: "" }))
    : option === "resolution" ? (model?.resolutions ?? []).map(value => ({ value, label: value, detail: "" }))
    : option === "duration" ? (model?.durationsSeconds ?? []).map(value => ({ value: String(value), label: `${value}s`, detail: "" }))
    : Array.from({ length: MEDIA_STUDIO_MAX_COUNT }, (_, i) => ({ value: String(i + 1), label: String(i + 1), detail: "" }));
  function select(value: string) {
    controller.setDraft(previous => {
      if (option === "mode") return withMediaStudioMode(previous, value as typeof previous.mode);
      if (option === "model") return { ...previous, modelId: value, resolution: null, durationSeconds: null };
      if (option === "ratio") return { ...previous, aspectRatio: value };
      if (option === "resolution") return { ...previous, resolution: value };
      if (option === "duration") return { ...previous, durationSeconds: Number(value) };
      return { ...previous, count: Number(value) };
    });
    onClose();
  }
  return <Sheet title={titles[option]} onClose={onClose}><ScrollView contentContainerClassName={option === "ratio" ? "flex-row flex-wrap gap-2 p-4" : "gap-2 p-4"}>{choices.map(choice => <Pressable key={choice.value} accessibilityRole="button" accessibilityLabel={choice.label} onPress={() => select(choice.value)} className="flex-row items-center gap-3 rounded-xl border border-border bg-card-alt p-3 active:opacity-70">{option === "ratio" ? <MediaRatioGlyph ratio={choice.value} /> : null}<View><AppText className="font-sans text-sm text-foreground">{choice.label}</AppText>{choice.detail ? <AppText className="font-sans text-xs text-foreground-muted">{choice.detail}</AppText> : null}</View></Pressable>)}</ScrollView></Sheet>;
}
