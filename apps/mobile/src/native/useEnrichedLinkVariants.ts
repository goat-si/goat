import { use, useMemo } from "react";
import { Image, useWindowDimensions } from "react-native";
import type { LinkPillContent, MarkdownStyle } from "react-native-enriched-markdown";
import type { ComposerContextRecord } from "@goat2/contracts";
import { MarkdownImageAvailableWidthContext } from "../components/markdown/markdownMediaContext";
import { contextChipAccent, contextChipPresentation } from "../lib/composerChipPresentation";
import { CONTEXT_CHIP_ICON_SOURCES } from "../lib/contextChipIcons.generated";
import { FONT_FAMILIES } from "../lib/fontFamilies";
import { contextChipIconSource } from "../lib/contextChipIconSource";
import { markdownFileIconSource } from "../lib/markdownFileIcons";
import { markdownLinkIcon } from "../lib/markdownLinkIcons";
import { useUniwindTheme } from "../lib/useUniwindTheme";
import { resolveMarkdownFileIcon, resolveMarkdownLinkPresentation } from "../lib/markdownLinks";
import type {
  MarkdownLinkCustomization,
  SelectableMarkdownTextProps,
} from "./SelectableMarkdownText.types";
import {
  enrichedContextLinkPresentation,
  enrichedLinkPillMaxWidth,
  enrichedLinkVariantPattern,
  enrichedSkillDisplayName,
  enrichedSkillReference,
  enrichedThreadLinkPresentation,
} from "../lib/enrichedLinkPresentation";

function chipCustomization(
  chip: ReturnType<typeof enrichedContextLinkPresentation>,
): MarkdownLinkCustomization | undefined {
  if (!chip) return undefined;
  return {
    label: chip.label,
    icon: contextChipIconSource(chip.icon),
    chip: {
      accent: chip.accent,
      tintsIcon: chip.icon.kind === "chip",
      ...(chip.neutralPill ? { neutralPill: true } : {}),
    },
  };
}

export function enrichedContextLinkCustomization(
  href: string,
  records?: ReadonlyArray<ComposerContextRecord>,
) {
  return chipCustomization(enrichedContextLinkPresentation(href, records));
}

export function enrichedThreadLinkCustomization(href: string) {
  return chipCustomization(enrichedThreadLinkPresentation(href));
}

export function withChipIcon(
  customization: MarkdownLinkCustomization | undefined,
  iconUri: string | undefined,
): MarkdownLinkCustomization | undefined {
  return iconUri && customization?.chip
    ? {
        ...customization,
        icon: { uri: iconUri },
        chip: { ...customization.chip, tintsIcon: false },
      }
    : customization;
}

function presentation(
  url: string,
  props: Pick<SelectableMarkdownTextProps, "linkCustomization" | "skills" | "textStyle">,
): MarkdownLinkCustomization | undefined {
  const custom = props.linkCustomization?.(url);
  if (custom) return custom;
  const context = enrichedContextLinkCustomization(url);
  if (context) return context;
  const skill = enrichedSkillReference(url, props.skills);
  if (skill)
    return {
      label: enrichedSkillDisplayName(skill),
      icon: CONTEXT_CHIP_ICON_SOURCES.skill,
      chip: { accent: contextChipPresentation("skill").accent, tintsIcon: true },
    };
  const link = resolveMarkdownLinkPresentation(url);
  if (link.kind === "file")
    return {
      label: link.label,
      icon: markdownFileIconSource(link.icon),
      chip: { accent: contextChipPresentation("mention").accent, tintsIcon: false },
    };
  const icon = link.kind === "external" ? markdownLinkIcon(link.host) : null;
  return icon
    ? {
        color: props.textStyle.linkColor,
        icon: icon.source,
        ...(icon.tints ? { iconTintColor: props.textStyle.linkColor } : {}),
      }
    : undefined;
}

export function useEnrichedLinkVariants(
  urls: ReadonlyArray<string>,
  props: SelectableMarkdownTextProps,
  fileHrefs: ReadonlySet<string>,
) {
  const { linkCustomization, skills, textStyle, fileEmbedLabel } = props;
  const theme = useUniwindTheme();
  // The feed passes its text column; elsewhere the window bounds it.
  const columnWidth = use(MarkdownImageAvailableWidthContext);
  const windowWidth = useWindowDimensions().width;
  const neutralPillMaxWidth = enrichedLinkPillMaxWidth(
    columnWidth > 0 ? Math.min(columnWidth, windowWidth) : windowWidth,
  );
  const links = useMemo(() => {
    const byUrl = new Map<string, MarkdownLinkCustomization>();
    for (const url of urls) {
      if (byUrl.has(url)) continue;
      const label = fileHrefs.has(url) ? fileEmbedLabel?.(url, false) : null;
      const value = label
        ? {
            label,
            color: textStyle.fileTextColor,
            icon: markdownFileIconSource(resolveMarkdownFileIcon(label)),
          }
        : presentation(url, { linkCustomization, skills, textStyle });
      if (value) byUrl.set(url, value);
    }
    return byUrl;
  }, [urls, linkCustomization, skills, textStyle, fileHrefs, fileEmbedLabel]);
  const chipForegrounds = useMemo(
    () =>
      new Map(
        [...links].map(([url, link]) => [
          url,
          link.chip
            ? (contextChipAccent(link.chip.accent, theme, textStyle.color) ?? textStyle.color)
            : undefined,
        ]),
      ),
    [links, textStyle, theme],
  );
  const linkVariants = useMemo<MarkdownStyle["linkVariants"]>(
    () =>
      Object.fromEntries(
        [...links].map(([url, link]) => {
          const chipForeground = chipForegrounds.get(url);
          const isNeutralPill = link.chip?.neutralPill === true;
          return [
            enrichedLinkVariantPattern(url),
            {
              pill: {
                borderColor: isNeutralPill
                  ? (textStyle.contextChipBorderColor ?? textStyle.dividerColor)
                  : "transparent",
                borderWidth: isNeutralPill ? 1 : 0,
                borderRadius: 6,
                paddingHorizontal: isNeutralPill ? 6 : 5,
                paddingVertical: 2,
                // A thread chip shows a title of any length; leave its line room for the punctuation around it.
                ...(isNeutralPill ? { maxWidth: neutralPillMaxWidth } : {}),
              },
              fontFamily: isNeutralPill || chipForeground ? FONT_FAMILIES.medium : textStyle.fontFamily,
              color: isNeutralPill
                ? textStyle.color
                : (chipForeground ?? link.color ?? textStyle.fileTextColor),
              underline: false,
              backgroundColor: isNeutralPill ? textStyle.codeBackgroundColor : "transparent",
            },
          ];
        }),
      ),
    [chipForegrounds, links, neutralPillMaxWidth, textStyle],
  );
  const linkPillContent = useMemo<Record<string, LinkPillContent>>(
    () =>
      Object.fromEntries(
        [...links].map(([url, link]) => [
          url,
          {
            label: link.label,
            iconUri: link.icon ? Image.resolveAssetSource(link.icon)?.uri : undefined,
            iconTintColor: link.chip?.tintsIcon
              ? link.chip.neutralPill
                ? textStyle.mutedColor
                : chipForegrounds.get(url)
              : link.iconTintColor,
          },
        ]),
      ),
    [chipForegrounds, links, textStyle.mutedColor],
  );
  return { linkVariants, linkPillContent };
}
