import {
  composerCapabilityDetail,
  type ComposerCapabilityItem,
} from "@goat/client-runtime/composerCapabilityItems";
import { Image } from "expo-image";
import {
  resolveProviderSkillSourceKind,
  type ProviderSkillSourceKind,
} from "@goat/client-runtime/providerSkills";
import type {
  PullRequestContextMetadata,
  ScopedThreadRef,
  ServerProviderSkill,
  ServerProviderSlashCommand,
} from "@goat/contracts";
import type { ComposerTriggerKind } from "@goat/shared/composerTrigger";
import { formatProviderSkillDisplayName } from "@goat2/client/inline-skills";
import { memo } from "react";
import { Pressable, ScrollView, StyleSheet, View, type ViewStyle } from "react-native";

import { SymbolView, type AppSymbolName } from "../../components/ui/AppSymbol";
import {
  BrowserUseIcon,
  ComputerUseIcon,
  PhoneUseIcon,
} from "../../components/ui/SurfaceUseIcons";
import { AppText as Text } from "../../components/ui/AppText";
import { GlassSurface } from "../../components/ui/GlassSurface";
import { PierreEntryIcon } from "../../components/PierreEntryIcon";
import { ProviderIcon } from "../../components/ProviderIcon";
import { pullRequestStatus } from "../pull-requests/pullRequestStatus";
import type { ComposerModelItem } from "./composerModelMentions";
import {
  mobileTriggerEmptyMessage,
  type MobileMentionCategoryItem,
} from "./composerTriggerParity";

export type ComposerCommandItem = (
  | {
      readonly id: string;
      readonly type: "pull-request";
      readonly pullRequest: PullRequestContextMetadata;
      readonly label: string;
      readonly description: string;
    }
  | {
      readonly id: string;
      readonly type: "path";
      readonly path: string;
      readonly kind: "file" | "directory";
      readonly label: string;
      readonly description: string;
    }
  | {
      readonly id: string;
      readonly type: "thread";
      readonly thread: ScopedThreadRef;
      readonly label: string;
      readonly description: string;
    }
  | {
      readonly id: string;
      readonly type: "slash-command";
      readonly command: string;
      readonly label: string;
      readonly description: string;
    }
  | {
      readonly id: string;
      readonly type: "provider-slash-command";
      readonly command: ServerProviderSlashCommand;
      readonly label: string;
      readonly description: string;
    }
  | {
      readonly id: string;
      readonly type: "skill";
      readonly skill: ServerProviderSkill;
      readonly label: string;
      readonly description: string;
      readonly harnessLabel?: string;
    }
  | {
      readonly id: string;
      readonly type: "skill-harness-group";
      readonly harness: string;
      readonly count: number;
      readonly expanded: boolean;
      readonly label: string;
      readonly description: string;
    }
  | {
      readonly id: "capability:phone";
      readonly type: "phone-capability";
      readonly label: string;
      readonly description: string;
    }
  | MobileMentionCategoryItem
  | ComposerCapabilityItem
  | ComposerModelItem
) & {
  readonly section?: string;
};

interface ComposerCommandPopoverProps {
  readonly items: ReadonlyArray<ComposerCommandItem>;
  readonly triggerKind: ComposerTriggerKind | null;
  readonly query?: string;
  readonly isLoading: boolean;
  readonly error?: string | null;
  readonly onSelect: (item: ComposerCommandItem) => void;
  readonly onDismiss?: () => void;
  readonly onRetrySearch?: () => void;
}

function PopoverSurface(props: { readonly children: React.ReactNode; readonly style?: ViewStyle }) {
  const baseStyle: ViewStyle = {
    borderRadius: 16,
    overflow: "hidden",
    ...props.style,
  };

  return (
    <GlassSurface
      glassEffectStyle="clear"
      tintColorClassName="accent-glass-surface"
      style={baseStyle}
    >
      {props.children}
    </GlassSurface>
  );
}

const SKILL_SOURCE_SYMBOL_BY_KIND: Record<ProviderSkillSourceKind, AppSymbolName> = {
  builtin: "desktopcomputer",
  goat: "star",
  app: "square.grid.2x2",
  repo: "folder",
  project: "folder",
  personal: "person.crop.circle",
  system: "gearshape",
  other: "cube",
};

const SKILL_SOURCE_LABEL_BY_KIND: Record<ProviderSkillSourceKind, string> = {
  builtin: "Built in",
  goat: "GOAT",
  app: "App",
  repo: "Repo",
  project: "Project",
  personal: "Personal",
  system: "System",
  other: "Provider",
};

function itemIcon(item: ComposerCommandItem): AppSymbolName | null {
  switch (item.type) {
    case "pull-request":
      return pullRequestStatus(item.pullRequest).icon;
    case "slash-command":
    case "provider-slash-command":
      return "terminal";
    case "skill":
      return SKILL_SOURCE_SYMBOL_BY_KIND[resolveProviderSkillSourceKind(item.skill)];
    case "skill-harness-group":
      return item.expanded ? "chevron.down" : "chevron.right";
    case "category":
      switch (item.prefix) {
        case "@skill:":
          return "cube";
        case "@app:":
          return "desktopcomputer";
        case "@file:":
          return "folder";
        case "@thread:":
          return "text.bubble";
      }
      return "square.grid.2x2";
    case "path":
    case "model":
      return null;
    case "thread":
      return "text.bubble";
    case "capability":
    case "phone-capability":
      return null;
  }
}

function groupLabel(triggerKind: ComposerTriggerKind | null): string | null {
  switch (triggerKind) {
    case "pull-request":
      return "Pull requests";
    case "slash-command":
      return "Commands";
    case "skill":
      return "Skills";
    case "path":
      return "Mentions";
    default:
      return null;
  }
}

interface ItemSection {
  readonly title: string | null;
  readonly items: ReadonlyArray<ComposerCommandItem>;
}

function groupItemsBySection(
  items: ReadonlyArray<ComposerCommandItem>,
  fallbackLabel: string | null,
): ReadonlyArray<ItemSection> {
  const sections: Array<{ title: string | null; items: ComposerCommandItem[] }> = [];
  for (const item of items) {
    const title = item.section ?? fallbackLabel;
    const last = sections.at(-1);
    if (last && last.title === title) {
      last.items.push(item);
    } else {
      sections.push({ title, items: [item] });
    }
  }
  return sections;
}

/**
 * Matches desktop GOAT 2 (`useComposerTriggers.ts:153`): any active (non-dismissed) trigger
 * shows the popover, including empty and loading states for `$`, `/`, `@`, and `#`.
 */
export function shouldShowComposerMenu(menu: {
  readonly trigger: { readonly kind: ComposerTriggerKind } | null;
  readonly items?: ReadonlyArray<unknown>;
  readonly error?: string | null;
}): boolean {
  return menu.trigger !== null;
}

export function emptyText(
  triggerKind: ComposerTriggerKind | null,
  isLoading: boolean,
  query?: string,
): string {
  return mobileTriggerEmptyMessage(triggerKind, isLoading, query);
}

const CommandRow = memo(function CommandRow(props: {
  readonly item: ComposerCommandItem;
  readonly onPress: () => void;
  readonly isLast: boolean;
  readonly isSlashSkill: boolean;
}) {
  const iconName = itemIcon(props.item);
  const inactive =
    props.item.type === "capability" && props.item.availability.state !== "available";
  // A row that opens setup still acts on press, so only rows that do nothing read as disabled.
  const inert =
    inactive &&
    props.item.type === "capability" &&
    !(props.item.availability.state === "unavailable" && props.item.availability.setup);
  const description =
    props.item.type === "capability"
      ? composerCapabilityDetail(props.item)
      : props.item.description;
  const skillSourceLabel =
    props.item.type === "skill"
      ? (props.item.harnessLabel ??
        SKILL_SOURCE_LABEL_BY_KIND[resolveProviderSkillSourceKind(props.item.skill)])
      : null;

  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={
        props.item.type === "skill-harness-group"
          ? `${props.item.label}, ${props.item.description}`
          : undefined
      }
      accessibilityHint={inactive ? description : undefined}
      accessibilityState={
        props.item.type === "skill-harness-group"
          ? { expanded: props.item.expanded }
          : inert
            ? { disabled: true }
            : undefined
      }
      onPress={props.onPress}
      className="flex-row items-center gap-2.5 border-border px-3.5 py-2.5 active:opacity-60"
      style={{ borderBottomWidth: props.isLast ? 0 : StyleSheet.hairlineWidth }}
    >
      {props.item.type === "path" ? (
        <PierreEntryIcon path={props.item.path} kind={props.item.kind} size={16} />
      ) : props.item.type === "model" ? (
        <ProviderIcon
          provider={props.item.option.providerDriver}
          iconUrl={props.item.option.providerIconUrl}
          size={16}
        />
      ) : props.item.type === "capability" && props.item.app?.icon !== undefined ? (
        <Image
          accessibilityIgnoresInvertColors
          source={{ uri: props.item.app.icon }}
          style={{ width: 16, height: 16, borderRadius: 3 }}
        />
      ) : props.item.type === "capability" ? (
        props.item.capability === "browser" ? (
          <BrowserUseIcon size={15} colorClassName="accent-icon-subtle" />
        ) : (
          <ComputerUseIcon size={15} colorClassName="accent-icon-subtle" />
        )
      ) : props.item.type === "phone-capability" ? (
        <PhoneUseIcon size={15} colorClassName="accent-icon-subtle" />
      ) : props.item.type === "category" && props.item.prefix === "@app:" ? (
        <ComputerUseIcon size={15} colorClassName="accent-icon-subtle" />
      ) : iconName ? (
        <SymbolView
          name={iconName}
          size={14}
          tintColorClassName={
            props.item.type === "pull-request"
              ? pullRequestStatus(props.item.pullRequest).tint
              : "accent-icon-subtle"
          }
          type="monochrome"
        />
      ) : null}
      <Text
        className={
          !inactive
            ? "shrink-0 text-base font-goat-medium text-foreground"
            : "shrink-0 text-base font-goat-medium text-foreground-muted"
        }
        numberOfLines={1}
      >
        {props.isSlashSkill && props.item.type === "skill" ? (
          <>
            <Text className="text-foreground-muted">/skill:</Text>
            {formatProviderSkillDisplayName(props.item.skill)}
          </>
        ) : (
          props.item.label
        )}
      </Text>
      {description ? (
        <Text className="min-w-0 flex-1 text-xs text-foreground-muted" numberOfLines={1}>
          {description}
        </Text>
      ) : null}
      {props.item.type === "category" ? (
        <Text className="shrink-0 text-xs text-foreground-tertiary">{props.item.prefix}</Text>
      ) : null}
      {skillSourceLabel ? (
        <Text className="shrink-0 text-3xs font-goat-medium text-foreground-tertiary">
          {skillSourceLabel}
        </Text>
      ) : null}
    </Pressable>
  );
});

export const ComposerCommandPopover = memo(function ComposerCommandPopover(
  props: ComposerCommandPopoverProps,
) {
  const fallbackLabel = groupLabel(props.triggerKind);
  const sections = groupItemsBySection(props.items, fallbackLabel);
  const headerLabel = sections.length === 0 ? fallbackLabel : null;

  return (
    <PopoverSurface>
      {headerLabel || (props.onDismiss && sections.length === 0) ? (
        <View className="flex-row items-center justify-between px-3.5 pt-2.5 pb-1">
          {headerLabel ? (
            <Text className="text-3xs font-goat-bold tracking-[0.8px] uppercase text-foreground-muted">
              {headerLabel}
            </Text>
          ) : (
            <View />
          )}
          {props.onDismiss ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Dismiss suggestions"
              hitSlop={8}
              onPress={props.onDismiss}
              className="active:opacity-60"
            >
              <SymbolView
                name="xmark"
                size={12}
                tintColorClassName="accent-icon-subtle"
                type="monochrome"
              />
            </Pressable>
          ) : null}
        </View>
      ) : null}
      {props.items.length > 0 ? (
        <ScrollView
          className="max-h-[220px]"
          keyboardShouldPersistTaps="always"
          showsVerticalScrollIndicator={false}
        >
          {props.error ? (
            <View className="flex-row items-center justify-between gap-2 px-3.5 py-2">
              <Text
                accessibilityRole="alert"
                className="min-w-0 flex-1 text-xs text-foreground-tertiary"
              >
                {props.error}
              </Text>
              {props.onRetrySearch ? (
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel="Retry search"
                  onPress={props.onRetrySearch}
                  className="shrink-0 active:opacity-60"
                >
                  <Text className="text-xs font-goat-medium text-foreground">Retry</Text>
                </Pressable>
              ) : null}
            </View>
          ) : null}
          {sections.map((section, sectionIndex) => (
            <View key={`${section.title ?? "default"}:${sectionIndex}`}>
              {section.title || (sectionIndex === 0 && props.onDismiss) ? (
                <View className="flex-row items-center justify-between px-3.5 pt-2.5 pb-1">
                  {section.title ? (
                    <Text className="text-3xs font-goat-bold tracking-[0.8px] uppercase text-foreground-muted">
                      {section.title}
                    </Text>
                  ) : (
                    <View />
                  )}
                  {sectionIndex === 0 && props.onDismiss ? (
                    <Pressable
                      accessibilityRole="button"
                      accessibilityLabel="Dismiss suggestions"
                      hitSlop={8}
                      onPress={props.onDismiss}
                      className="active:opacity-60"
                    >
                      <SymbolView
                        name="xmark"
                        size={12}
                        tintColorClassName="accent-icon-subtle"
                        type="monochrome"
                      />
                    </Pressable>
                  ) : null}
                </View>
              ) : null}
              {section.items.map((item, itemIndex) => (
                <CommandRow
                  key={item.id}
                  item={item}
                  onPress={() => props.onSelect(item)}
                  isLast={
                    sectionIndex === sections.length - 1 && itemIndex === section.items.length - 1
                  }
                  isSlashSkill={props.triggerKind === "slash-command" && item.type === "skill"}
                />
              ))}
            </View>
          ))}
          {props.isLoading ? (
            <View className="px-3.5 py-2">
              <Text className="text-xs text-foreground-tertiary">Loading more…</Text>
            </View>
          ) : null}
        </ScrollView>
      ) : (
        <View className="flex-row items-center justify-between gap-2 px-3.5 py-2.5">
          <Text className="min-w-0 flex-1 text-xs text-foreground-tertiary">
            {props.error ?? emptyText(props.triggerKind, props.isLoading, props.query)}
          </Text>
          {props.error && props.onRetrySearch ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Retry search"
              onPress={props.onRetrySearch}
              className="shrink-0 active:opacity-60"
            >
              <Text className="text-xs font-goat-medium text-foreground">Retry</Text>
            </Pressable>
          ) : null}
        </View>
      )}
    </PopoverSurface>
  );
});
