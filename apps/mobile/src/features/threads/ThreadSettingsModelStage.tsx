import { formatProviderUpdateRequiredNotice } from "@goat2/client-runtime/providerUpdateRequiredModels";
import { LegendList, type LegendListRef } from "@legendapp/list/react-native";
import { useEffect, useRef, useState } from "react";
import {
  Platform,
  Pressable,
  RefreshControl,
  ScrollView,
  StyleSheet,
  TextInput,
  View,
} from "react-native";
import { useKeyboardState } from "react-native-keyboard-controller";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { ProviderIcon } from "../../components/ProviderIcon";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { Menu } from "../../components/ui/Menu";
import { useSafeGT } from "../../i18n/safeGT";
import { cn } from "../../lib/cn";
import type { ModelOption } from "../../lib/modelOptions";
import { useThreadSettingsCatalogRefresh } from "./ThreadSettingsCatalog";
import {
  EffortSliderRow,
  ThreadSettingsFooter,
  effortTitle,
  useThreadSettingsControls,
} from "./ThreadSettingsControls";
import type { ThreadSettingsSessionValue } from "./thread-settings-session";
import { visibleCatalogModels } from "./thread-settings-sheet-state";

/** The dock's favorites tab; provider tabs use their provider key. */
export const FAVORITES_TAB = "favorites";

/** The open tab: favorites, the filtered provider, else the provider of the model in use. */
export function activeProviderTab(session: ThreadSettingsSessionValue): string | null {
  if (session.favoritesOnly) return FAVORITES_TAB;
  return (
    session.providerFilter ??
    session.appliedModel?.providerKey ??
    session.providerGroups[0]?.providerKey ??
    null
  );
}

/** The rows the open tab lists: one provider's models, or favorites (all models while searching). */
export function providerTabModels(session: ThreadSettingsSessionValue, tab: string | null) {
  const showLegacy = session.manageHidden || session.showLegacy;
  const searching = session.searchQuery.trim().length > 0;
  const groups =
    tab === FAVORITES_TAB
      ? session.providerGroups
      : session.providerGroups.filter((group) => group.providerKey === tab);
  const models = groups.flatMap((group) =>
    visibleCatalogModels({
      models: group.models,
      providerLabel: group.providerLabel,
      query: session.searchQuery,
      favoriteKeys: session.favoriteKeys,
      favoritesOnly: tab === FAVORITES_TAB && !searching,
      showLegacy,
      isDisplayed: session.isApplied,
    }),
  );
  const updateRequired = tab === FAVORITES_TAB ? undefined : groups[0]?.updateRequired;
  return {
    models,
    notice: updateRequired
      ? formatProviderUpdateRequiredNotice(updateRequired, session.searchQuery)
      : null,
  };
}

function ProviderDock(props: { readonly session: ThreadSettingsSessionValue; readonly tab: string | null }) {
  const gt = useSafeGT();
  const { session } = props;
  const choose = (tab: string) => {
    session.setSearchQuery("");
    if (tab === FAVORITES_TAB) {
      session.setFavoritesOnly(true);
      session.setProviderFilter(null);
      return;
    }
    session.setFavoritesOnly(false);
    session.setProviderFilter(tab);
  };
  const tabs = [
    { key: FAVORITES_TAB, label: gt("Favorites"), driver: undefined, iconUrl: undefined },
    ...session.providerGroups.map((group) => ({
      key: group.providerKey,
      label: group.providerLabel,
      driver: group.models[0]?.providerDriver ?? group.providerKey,
      iconUrl: group.models[0]?.providerIconUrl,
    })),
  ];
  return (
    <ScrollView
      horizontal
      nestedScrollEnabled={false}
      showsHorizontalScrollIndicator={false}
      keyboardShouldPersistTaps="handled"
      className="grow-0"
      contentContainerClassName="gap-1 px-3 pb-2"
    >
      {tabs.map((tab) => {
        const active = tab.key === props.tab;
        return (
          <Pressable
            key={tab.key}
            accessibilityRole="tab"
            accessibilityState={{ selected: active }}
            accessibilityLabel={tab.label}
            onPress={() => choose(tab.key)}
            className={cn(
              "min-h-11 flex-row items-center gap-1.5 rounded-xl border px-3",
              active ? "border-border bg-grouped-card shadow-sm" : "border-transparent active:bg-subtle",
            )}
          >
            {tab.key === FAVORITES_TAB ? (
              <SymbolView
                name={active ? "star.fill" : "star"}
                size={14}
                tintColorClassName={active ? "accent-icon" : "accent-icon-muted"}
                type="monochrome"
              />
            ) : (
              <>
                <ProviderIcon iconUrl={tab.iconUrl} provider={tab.driver} size={14} />
                <Text
                  className={cn(
                    "text-sm",
                    active ? "font-goat-semibold text-foreground" : "font-goat-medium text-foreground-muted",
                  )}
                >
                  {tab.label}
                </Text>
              </>
            )}
          </Pressable>
        );
      })}
    </ScrollView>
  );
}

function PickerModelRow(props: {
  readonly session: ThreadSettingsSessionValue;
  readonly option: ModelOption;
  readonly showProviderIcon: boolean;
}) {
  const { session, option } = props;
  const selected = session.isApplied(option);
  const favorite = session.favoriteKeys.has(option.key);
  const inert = option.isUnavailable === true || option.isHidden === true;
  return (
    <View className={cn("min-h-11 flex-row items-center rounded-xl pl-3", selected && "bg-thread-selected")}>
      <Pressable
        accessibilityRole="radio"
        accessibilityState={{ checked: selected, disabled: inert }}
        accessibilityLabel={[
          option.label,
          option.subtitle,
          props.showProviderIcon ? option.providerLabel : undefined,
          option.isDefault ? "Default" : undefined,
          option.isLegacy ? "Legacy" : undefined,
          option.isHidden ? "Hidden" : undefined,
          option.isUnavailable ? "Unavailable" : undefined,
        ]
          .filter(Boolean)
          .join(", ")}
        disabled={inert}
        onPress={() => session.selectModel(option)}
        className="min-h-11 min-w-0 flex-1 flex-row items-center gap-2 active:opacity-70"
      >
        {props.showProviderIcon ? (
          <ProviderIcon iconUrl={option.providerIconUrl} provider={option.providerDriver} size={15} />
        ) : null}
        <View className="min-w-0 shrink py-1">
          <View className="min-w-0 flex-row items-center gap-2">
            <Text
              numberOfLines={1}
              ellipsizeMode="middle"
              className={cn(
                "min-w-0 shrink text-[15px] text-foreground",
                selected ? "font-goat-semibold" : "font-goat-medium",
                inert && "text-foreground-muted",
              )}
            >
              {option.label}
            </Text>
            {option.isDefault ? <Text className="text-xs text-foreground-tertiary">Default</Text> : null}
            {option.isLegacy ? <Text className="text-xs text-foreground-tertiary">Legacy</Text> : null}
            {option.isHidden ? <Text className="text-xs text-foreground-tertiary">Hidden</Text> : null}
            {option.isUnavailable ? <Text className="text-xs text-foreground-muted">Unavailable</Text> : null}
          </View>
          {option.subtitle ? (
            // The sub-provider route (e.g. two OpenCode routes to the same model) tells same-named rows apart.
            <Text numberOfLines={1} className="text-xs text-foreground-muted">
              {option.subtitle}
            </Text>
          ) : null}
        </View>
      </Pressable>
      {session.manageHidden && option.canHide ? (
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={(option.isHidden ? "Show" : "Hide") + " model: " + option.providerLabel + ", " + option.label}
          accessibilityState={{ disabled: session.pendingHiddenKeys.has(option.key) }}
          disabled={session.pendingHiddenKeys.has(option.key)}
          onPress={() => session.toggleHidden(option)}
          className="size-11 items-center justify-center"
        >
          <SymbolView
            name={option.isHidden ? "eye.slash" : "eye"}
            size={16}
            tintColorClassName={option.isHidden ? "accent-icon-subtle" : "accent-icon"}
            type="monochrome"
          />
        </Pressable>
      ) : null}
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={(favorite ? "Remove from" : "Add to") + " favorites: " + option.providerLabel + ", " + option.label}
        accessibilityState={{ disabled: !session.favoritesLoaded, selected: favorite }}
        disabled={!session.favoritesLoaded}
        onPress={() => session.toggleFavorite(option)}
        className="size-11 items-center justify-center"
      >
        <SymbolView
          name={favorite ? "star.fill" : "star"}
          size={16}
          tintColorClassName={favorite ? "accent-icon" : "accent-icon-subtle"}
          type="monochrome"
        />
      </Pressable>
    </View>
  );
}

/** A bot's "Same as GOAT Bot" style choice: follows another model instead of pinning one. */
function InheritedModelRow(props: { readonly session: ThreadSettingsSessionValue }) {
  const choice = props.session.inheritedModelChoice;
  if (!choice) return null;
  return (
    <Pressable
      accessibilityRole="radio"
      accessibilityState={{ checked: choice.selected }}
      accessibilityLabel={choice.label}
      onPress={choice.select}
      className={cn(
        "mb-1 min-h-11 justify-center rounded-xl px-3 active:opacity-70",
        choice.selected && "bg-thread-selected",
      )}
    >
      <Text
        numberOfLines={1}
        className={cn("text-[15px] text-foreground", choice.selected ? "font-goat-semibold" : "font-goat-medium")}
      >
        {choice.label}
      </Text>
    </Pressable>
  );
}

function SearchLine(props: { readonly session: ThreadSettingsSessionValue; readonly tab: string | null }) {
  const gt = useSafeGT();
  const { session } = props;
  const providerLabel = session.providerGroups.find((group) => group.providerKey === props.tab)?.providerLabel;
  const placeholder =
    props.tab === FAVORITES_TAB || !providerLabel
      ? gt("Search all models")
      : gt("Search {provider} models", { provider: providerLabel });
  const filters = [
    ...(session.hasLegacyModels
      ? [{ id: "show-legacy", title: gt("Show legacy models"), on: session.showLegacy, toggle: () => session.setShowLegacy(!session.showLegacy) }]
      : []),
    { id: "manage-hidden", title: gt("Manage hidden models"), on: session.manageHidden, toggle: () => session.setManageHidden(!session.manageHidden) },
  ];
  const filtered = filters.some((filter) => filter.on);
  return (
    <View
      className="min-h-11 flex-row items-center gap-2 border-border-subtle pl-3"
      style={{ borderBottomWidth: StyleSheet.hairlineWidth }}
    >
      <SymbolView name="magnifyingglass" size={15} tintColorClassName="accent-icon-subtle" type="monochrome" />
      <TextInput
        accessibilityLabel={placeholder}
        autoCapitalize="none"
        autoCorrect={false}
        className="min-h-11 min-w-0 flex-1 py-0 text-base text-foreground"
        style={{ includeFontPadding: false, textAlignVertical: "center" }}
        onChangeText={session.setSearchQuery}
        placeholder={placeholder}
        placeholderTextColorClassName="accent-placeholder"
        selectionColorClassName="accent-focus/32"
        cursorColorClassName="accent-focus"
        selectionHandleColorClassName="accent-focus"
        returnKeyType="search"
        value={session.searchQuery}
      />
      {session.searchQuery.length > 0 ? (
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Clear model search")}
          onPress={() => session.setSearchQuery("")}
          className="size-11 items-center justify-center"
        >
          <SymbolView name="xmark.circle.fill" size={16} tintColorClassName="accent-icon-subtle" type="monochrome" />
        </Pressable>
      ) : null}
      <Menu
        title={gt("Model filters")}
        actions={filters.map((filter) => ({ id: filter.id, title: filter.title, state: filter.on ? ("on" as const) : ("off" as const) }))}
        onPressAction={({ nativeEvent }) => filters.find((filter) => filter.id === nativeEvent.event)?.toggle()}
      >
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Filter models")}
          accessibilityState={{ selected: filtered }}
          className="size-11 items-center justify-center"
        >
          <SymbolView
            name={filtered ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease"}
            size={16}
            tintColorClassName={filtered ? "accent-icon" : "accent-icon-subtle"}
            type="monochrome"
          />
        </Pressable>
      </Menu>
    </View>
  );
}

/**
 * The model picker (stage two of the same sheet): a provider dock, a card with its own search at the
 * top and the models below, and the effort deck and dropdowns pinned in the thumb zone so a model
 * and its effort change in one place.
 */
export function ThreadSettingsModelStage(props: {
  readonly height: number;
  readonly onCollapse: () => void;
  readonly onClose: () => void;
}) {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const controls = useThreadSettingsControls();
  const { session } = controls;
  const [previewIndex, setPreviewIndex] = useState<number | null>(null);
  const { isRefreshingProviders, refreshProviders } = useThreadSettingsCatalogRefresh();
  // The keyboard takes the thumb zone while searching; the deck returns when it closes.
  const keyboardHeight = useKeyboardState((state) => (state.isVisible ? state.height : 0));
  const tab = activeProviderTab(session);
  const { models, notice } = providerTabModels(session, tab);
  // Open with the model in use on screen, however far down its provider lists it.
  const appliedIndex = models.findIndex((option) => session.isApplied(option));
  const listRef = useRef<LegendListRef>(null);
  const prevTabRef = useRef(tab);
  // Keep one mounted ScrollView across provider tab switches so Android BottomSheetBehavior
  // keeps its nestedScrollingChildRef attached to the live list instead of a detached view.
  // oxlint-disable-next-line goat/react-effect-budget -- Scroll the reused model list when switching provider tabs.
  useEffect(() => {
    if (prevTabRef.current === tab) return;
    prevTabRef.current = tab;
    if (appliedIndex > 3) {
      listRef.current?.scrollToIndex({ index: appliedIndex, viewPosition: 0.5, animated: false });
    } else {
      listRef.current?.scrollToOffset({ offset: 0, animated: false });
    }
  }, [tab, appliedIndex]);
  const searching = session.searchQuery.trim().length > 0;
  const emptyText =
    tab === FAVORITES_TAB && !searching
      ? gt("No favorite models")
      : searching
        ? gt("No matching models")
        : gt("No available models");

  return (
    <View className="bg-sheet" style={{ height: props.height }}>
      <View className="flex-row items-center px-2 pb-1 pt-2">
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Back to reasoning")}
          onPress={props.onCollapse}
          className="size-11 items-center justify-center rounded-full active:bg-subtle"
        >
          <SymbolView name="chevron.down" size={16} tintColorClassName="accent-icon" type="monochrome" />
        </Pressable>
        <Text accessibilityRole="header" className="flex-1 text-center text-base font-goat-semibold text-foreground">
          {gt("Model & reasoning")}
        </Text>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("Close")}
          onPress={props.onClose}
          className="size-11 items-center justify-center rounded-full active:bg-subtle"
        >
          <SymbolView name="xmark" size={15} tintColorClassName="accent-icon" type="monochrome" />
        </Pressable>
      </View>
      <ProviderDock session={session} tab={tab} />
      <View className="min-h-0 flex-1 px-3 pb-2">
        <View className="min-h-0 flex-1 overflow-hidden rounded-[20px] border border-border bg-grouped-card">
          <SearchLine session={session} tab={tab} />
          {/* Its own flex cell: the list gets exactly the space under the search line. */}
          <View className="min-h-0 flex-1">
            <LegendList
              ref={listRef}
              nestedScrollEnabled
              data={models}
              keyExtractor={(option) => option.key}
              estimatedItemSize={44}
              initialScrollIndex={appliedIndex > 3 ? { index: appliedIndex, viewPosition: 0.5 } : undefined}
              renderItem={({ item }) => (
                <PickerModelRow session={session} option={item} showProviderIcon={tab === FAVORITES_TAB} />
              )}
              contentContainerStyle={{ padding: 6, paddingBottom: keyboardHeight > 0 ? keyboardHeight : 6 }}
              keyboardShouldPersistTaps="handled"
              keyboardDismissMode="on-drag"
              showsVerticalScrollIndicator={false}
              ListHeaderComponent={searching ? undefined : <InheritedModelRow session={session} />}
              ListEmptyComponent={
                <View className="items-center px-8 py-10">
                  <Text className="text-center text-sm text-foreground-muted">{emptyText}</Text>
                </View>
              }
              ListFooterComponent={
                notice ? <Text className="mx-3 mt-2 text-xs text-foreground-muted">{notice}</Text> : undefined
              }
              refreshControl={
                // Android Material BottomSheetBehavior binds nestedScrollingChildRef to RefreshControl's
                // SwipeRefreshLayout (which always reports canScrollVertically(-1) === false), stealing
                // scroll-up drags to dismiss the formSheet. Catalog still refreshes on mount.
                Platform.OS !== "android" && session.environmentId ? (
                  <RefreshControl refreshing={isRefreshingProviders} onRefresh={refreshProviders} />
                ) : undefined
              }
            />
          </View>
        </View>
      </View>
      {keyboardHeight > 0 ? null : (
        <View style={{ paddingBottom: Math.max(insets.bottom, 12) }}>
          <View
            className="gap-1.5 border-border-subtle px-4 pb-2 pt-2.5"
            style={{ borderTopWidth: StyleSheet.hairlineWidth }}
          >
            <View className="flex-row items-center justify-between gap-3">
              <Text numberOfLines={1} className="min-w-0 shrink text-xs text-foreground-muted">
                {controls.modelLabel}
              </Text>
              <Text numberOfLines={1} className="text-xs font-goat-semibold text-foreground">
                {effortTitle(controls, previewIndex)}
              </Text>
            </View>
            <EffortSliderRow controls={controls} showLabels={false} onPreview={setPreviewIndex} />
          </View>
          <ThreadSettingsFooter controls={controls} />
        </View>
      )}
    </View>
  );
}
