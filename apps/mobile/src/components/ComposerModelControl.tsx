import { persistenceEnabled, supportsPersistence } from "@goat2/client/persistence";
import type { ModelSelection, ProviderDriverKind, ProviderOptionDescriptor } from "@goat2/contracts";
import {
  buildTraitsTriggerDisplay,
  getPromptControlledTraits,
  isReasoningSelect,
} from "@goat2/client-runtime/model-traits";
import { getProviderOptionCurrentValue } from "@goat2/shared/model";
import { View } from "react-native";
import { providerInstanceNameLabel, type ModelOption } from "../lib/modelOptions";
import { resolveProviderOptionDescriptors } from "../lib/providerOptions";
import { SymbolView } from "./ui/AppSymbol";
import { AppText as Text } from "./ui/AppText";
import { ComposerInlineControl } from "./ComposerToolbar";
import { ProviderIcon, ProviderInstanceIcon } from "./ProviderIcon";

// Speed shows as a bolt glyph, so its words leave the text summary.
function isSpeedDescriptor(descriptor: ProviderOptionDescriptor): boolean {
  return (
    (descriptor.id === "fastMode" && descriptor.type === "boolean") ||
    (descriptor.id === "serviceTier" &&
      descriptor.type === "select" &&
      descriptor.options.some(({ label }) => label === "Fast" || label === "Ultrafast"))
  );
}

/**
 * The composer's model trigger summary: the text labels, the Speed level drawn as one or two
 * monochrome bolts, and Persistent drawn as ∞ in place of the effort word.
 */
export function composerModelSummary(input: {
  readonly provider: ProviderDriverKind | undefined;
  readonly descriptors: ReadonlyArray<ProviderOptionDescriptor>;
  readonly selection: ModelSelection | null;
  readonly reportedSelection?: ModelSelection | null | undefined;
  readonly prompt: string;
}): { readonly label: string; readonly speedLabel: string | null; readonly persistent: boolean } {
  const persistent = supportsPersistence(input.descriptors) && persistenceEnabled(input.selection);
  const descriptors = input.descriptors.filter((descriptor) => descriptor.id !== "persistenceMode");
  const provider = input.provider;
  if (!provider) return { label: "", speedLabel: null, persistent };
  const promptTraits = getPromptControlledTraits(descriptors, input.prompt);
  const display = (shown: ReadonlyArray<ProviderOptionDescriptor>) =>
    buildTraitsTriggerDisplay({
      provider,
      descriptors: shown,
      primarySelectDescriptorId: promptTraits.primarySelectDescriptor?.id ?? null,
      ultrathinkPromptControlled: promptTraits.ultrathinkPromptControlled,
      modelSelection: input.selection,
      reportedModelSelection: input.reportedSelection,
    });
  return {
    label: display(
      descriptors.filter(
        (descriptor) =>
          !isSpeedDescriptor(descriptor) &&
          !(persistent && isReasoningSelect(descriptor)) &&
          !isDefaultAccessProgram(descriptor, input.selection, input.reportedSelection),
      ),
    ).label,
    speedLabel: display(descriptors).speedLabel,
    persistent,
  };
}

function SummaryGlyphs(props: { readonly speedLabel: string | null; readonly persistent: boolean; readonly size: number }) {
  if (!props.speedLabel && !props.persistent) return null;
  return (
    <View className="flex-row items-center" style={{ gap: 2 }}>
      {props.speedLabel ? (
        <View className="flex-row items-center">
          <SymbolView name="bolt.fill" size={props.size} tintColorClassName="accent-icon-muted" type="monochrome" />
          {props.speedLabel === "Ultrafast" ? (
            <SymbolView
              name="bolt.fill"
              size={props.size}
              tintColorClassName="accent-icon-muted"
              type="monochrome"
              style={{ marginLeft: -Math.round(props.size / 4) }}
            />
          ) : null}
        </View>
      ) : null}
      {props.persistent ? (
        <SymbolView name="infinity" size={props.size + 2} tintColorClassName="accent-icon-muted" type="monochrome" />
      ) : null}
    </View>
  );
}

export function ComposerModelControl(props: {
  readonly modelOption: ModelOption | null;
  readonly selection: ModelSelection | null;
  readonly provider: ProviderDriverKind | undefined;
  readonly reportedSelection?: ModelSelection | null | undefined;
  readonly prompt: string;
  readonly surfaceColor: string;
  readonly disabled?: boolean;
  readonly size?: "regular" | "large";
  readonly iconOnly?: boolean;
  readonly onPress: () => void;
}) {
  const summary = composerModelSummary({
    provider: props.provider,
    descriptors: resolveProviderOptionDescriptors({
      capabilities: props.modelOption?.capabilities,
      selections: props.selection?.options,
    }),
    selection: props.selection,
    reportedSelection: props.reportedSelection,
    prompt: props.prompt,
  });
  const badge = props.modelOption?.providerBadge;
  const label = props.modelOption?.label ?? props.selection?.model ?? "Choose model";
  const providerNameLabel = badge
    ? providerInstanceNameLabel({
        provider: props.modelOption?.providerDriver,
        iconUrl: props.modelOption?.providerIconUrl,
        displayName: badge.displayName,
        showBadge: badge.showBadge,
      })
    : null;
  const shortLabel = props.modelOption?.shortName ?? label;
  const textClassName =
    props.size === "large" ? "text-sm text-foreground-muted" : "text-xs text-foreground-muted";
  const glyphSize = props.size === "large" ? 13 : 11;
  const hasGlyphs = summary.speedLabel !== null || summary.persistent;
  const suffixText = providerNameLabel
    ? shortLabel + (summary.label ? " · " + summary.label : "")
    : summary.label;
  return (
    <ComposerInlineControl
      accessibilityLabel={[
        "Model and reasoning settings",
        label,
        badge?.showBadge ? badge.displayName : null,
        summary.label,
        summary.speedLabel,
        summary.persistent ? "Persistent" : null,
      ]
        .filter(Boolean)
        .join(", ")}
      size={props.size}
      disabled={props.disabled}
      emphasized
      renderIcon={(size) =>
        badge?.showBadge ? (
          <ProviderInstanceIcon
            iconUrl={props.modelOption?.providerIconUrl}
            provider={props.modelOption?.providerDriver}
            displayName={badge.displayName}
            accentColor={badge.accentColor}
            showBadge
            surfaceColor={props.surfaceColor}
            size={size}
          />
        ) : (
          <ProviderIcon
            iconUrl={props.modelOption?.providerIconUrl}
            provider={props.modelOption?.providerDriver}
            size={size}
          />
        )
      }
      label={providerNameLabel ?? shortLabel}
      labelEllipsizeMode={providerNameLabel ? "middle" : undefined}
      iconOnly={props.iconOnly}
      suffixWidth={providerNameLabel ? 96 : undefined}
      suffix={
        suffixText || hasGlyphs ? (
          <View className="min-w-0 flex-row items-center gap-1">
            <SummaryGlyphs speedLabel={summary.speedLabel} persistent={summary.persistent} size={glyphSize} />
            {suffixText ? (
              <Text className={"shrink " + textClassName} numberOfLines={1}>
                {suffixText}
              </Text>
            ) : null}
          </View>
        ) : undefined
      }
      maxWidth="100%"
      onPress={props.onPress}
    />
  );
}
/**
 * Codex's access program at its default (Standard) stays off the chip, as on web (owner decision
 * 2026-11-29, apps/web/src/providers/modelTraits.ts composerTraitsLabel); the sheet still shows it.
 */
function isDefaultAccessProgram(
  descriptor: ProviderOptionDescriptor,
  selection: ModelSelection | null,
  reported: ModelSelection | null | undefined,
): boolean {
  if (descriptor.id !== "cyberAccessProgram" || descriptor.type !== "select") return false;
  const value = getProviderOptionCurrentValue(descriptor, selection, reported);
  return value === "standard" || descriptor.options.find((option) => option.id === value)?.isDefault === true;
}
