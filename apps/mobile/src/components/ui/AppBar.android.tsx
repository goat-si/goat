import { useCallback, useRef, useState } from "react";
import { Keyboard, Pressable, TextInput, type TextInputInstance, View } from "react-native";
import { useHardwareBack } from "../../lib/backHandler";
import { useSafeGT } from "../../i18n/safeGT";
import { useToolbarLayout } from "./useToolbarLayout";
import { NativeStackScreenOptions } from "../../native/StackHeader";
import { AndroidWorkspaceSidebarButton } from "../../features/layout/workspace-sidebar-toolbar";
import { useAppearancePreferences } from "../../features/settings/appearance/AppearancePreferencesProvider";
import { AndroidScreenHeader } from "./AndroidScreenHeader";
import { AndroidAnchoredMenu } from "./AndroidAnchoredMenu";
import { useAndroidHeaderHorizontalInsets } from "./androidHeaderInsets.android";
import { ScreenHeaderButton } from "./ScreenHeaderButton.android";
import { SymbolView } from "./AppSymbol";
import { Menu } from "./Menu";
import { SearchField } from "./SearchField";
import { androidHeaderMenuActions, findHeaderMenuAction } from "./headerMenu.android";
import type { AppBarProps } from "./AppBar.types";
import { useAndroidControlSizing } from "./useAndroidControlSizing";

export function AppBar(props: AppBarProps) {
  const gt = useSafeGT();
  const { search } = props;
  const { paddingTop, paddingBottom } = useToolbarLayout();
  const { scale, buttonSize, iconSize, smallIconSize } = useAndroidControlSizing();
  const { themeVariables } = useAppearancePreferences();
  const {
    setContainerRef: setSearchHeaderRef,
    measure: measureSearchHeaderInsets,
    left: searchInsetLeft,
    right: searchInsetRight,
  } = useAndroidHeaderHorizontalInsets({ edgeTouchingByDefault: true });
  const inputRef = useRef<TextInputInstance>(null);
  const [searchOpen, setSearchOpen] = useState(false);
  const searching = search !== undefined && (searchOpen || search.value.length > 0);
  const onSearchChange = search?.onChangeText;
  const closeSearch = useCallback(() => {
    onSearchChange?.("");
    setSearchOpen(false);
    Keyboard.dismiss();
  }, [onSearchChange]);
  useHardwareBack(searching && search?.mode !== "inline", () => {
    closeSearch();
    return true;
  });
  const lastMenu = props.menus?.at(-1);
  // Unify trailing ellipsis and terminal options menus with collapsed header actions so narrow
  // split columns never render two adjacent menu buttons.
  const mergedTrailingEllipsisMenu =
    search?.mode !== "inline" &&
    (lastMenu?.icon === "ellipsis" || lastMenu?.icon === "terminal")
      ? lastMenu
      : undefined;
  const renderedMenus = mergedTrailingEllipsisMenu ? props.menus?.slice(0, -1) : props.menus;
  const menuView = renderedMenus?.map((menu) => {
    const actions = androidHeaderMenuActions(menu.items);
    const title = menu.status ?? menu.title;
    const onPressAction = ({ nativeEvent }: { nativeEvent: { event: string } }) => {
      const action = findHeaderMenuAction(menu.items, nativeEvent.event);
      if (action && !action.disabled) action.onPress();
    };
    if (search?.mode === "inline") {
      return (
        <Menu
          key={menu.title}
          actions={actions}
          isAnchoredToRight
          title={title}
          onPressAction={onPressAction}
        >
          <Pressable
            accessibilityLabel={menu.title}
            accessibilityRole="button"
            className="items-center justify-center rounded-full bg-subtle"
            style={{ width: buttonSize, height: buttonSize }}
          >
            <SymbolView
              name={menu.icon}
              size={smallIconSize}
              tintColorClassName="accent-header-foreground"
              type="monochrome"
            />
          </Pressable>
        </Menu>
      );
    }
    // The header icon button is a Compose button whose node a menu anchor cannot hide, so it
    // is the one control and opens the menu itself.
    return (
      <AndroidAnchoredMenu
        key={menu.title}
        actions={actions}
        title={title}
        onPressAction={onPressAction}
      >
        {(open) => (
          <ScreenHeaderButton accessibilityLabel={menu.title} icon={menu.icon} onPress={open} />
        )}
      </AndroidAnchoredMenu>
    );
  });
  const options = (
    <NativeStackScreenOptions
      options={{
        ...props.options,
        ...(props.matchSearchSurface
          ? { contentStyle: { backgroundColor: themeVariables["--color-header"] } }
          : undefined),
        headerShown: false,
        title: props.title,
      }}
      optionsVersion={props.optionsVersion}
    />
  );
  if (search?.mode === "inline") {
    return (
      <>
        {options}
        <View
          ref={setSearchHeaderRef}
          onLayout={measureSearchHeaderInsets}
          className="border-b border-header-border bg-header"
          style={{
            paddingTop,
            paddingBottom: 8.75 * scale,
            paddingLeft: 12 + searchInsetLeft,
            paddingRight: 12 + searchInsetRight,
            borderBottomWidth: 0,
          }}
        >
          <View className="flex-row items-center gap-2" style={{ minHeight: buttonSize }}>
            {props.onBack ? (
              <Pressable
                accessibilityLabel={gt("Navigate up")}
                accessibilityRole="button"
                hitSlop={8}
                onPress={props.onBack}
                className="items-center justify-center"
                style={{ width: buttonSize, height: buttonSize }}
              >
                <SymbolView
                  name="chevron.left"
                  size={iconSize}
                  tintColorClassName="accent-header-foreground"
                  type="monochrome"
                />
              </Pressable>
            ) : null}
            <View
              className="flex-1 flex-row items-center bg-input"
              style={{
                minHeight: Math.max(48, 38.5 * scale),
                gap: 8.75 * scale,
                borderRadius: 14 * scale,
                paddingHorizontal: 12.25 * scale,
              }}
            >
              <SymbolView
                name="magnifyingglass"
                size={Math.round(17 * scale)}
                tintColorClassName="accent-header-foreground"
                type="monochrome"
              />
              <TextInput
                accessibilityLabel={search.placeholder}
                autoCapitalize="none"
                onChangeText={search.onChangeText}
                value={search.value}
                placeholder={
                  search.compactToolbar
                    ? (search.compactPlaceholder ?? search.placeholder)
                    : search.placeholder
                }
                placeholderTextColorClassName="accent-placeholder"
                selectionColorClassName="accent-focus/32"
                cursorColorClassName="accent-focus"
                selectionHandleColorClassName="accent-focus"
                underlineColorAndroid="transparent"
                className="flex-1 text-base font-sans text-header-foreground"
                style={{ paddingVertical: 7 * scale }}
              />
            </View>
            {menuView}
          </View>
        </View>
      </>
    );
  }
  const header = (
    <AndroidScreenHeader
      title={props.title}
      subtitle={props.subtitle}
      onBack={props.onBack}
      leading={props.sidebar !== false ? <AndroidWorkspaceSidebarButton /> : undefined}
      leadingIsSplitSidebar={props.sidebar !== false}
      hideBottomBorder={props.hideBottomBorder}
      compact={props.compact}
      actions={
        search
          ? [
              {
                accessibilityLabel: search.placeholder,
                icon: "magnifyingglass",
                onPress: () => setSearchOpen(true),
              },
              ...(search.refreshInToolbar && search.onRefresh
                ? [
                    {
                      accessibilityLabel: search.refreshAccessibilityLabel ?? "Refresh",
                      icon: "arrow.clockwise" as const,
                      onPress: search.onRefresh,
                    },
                  ]
                : []),
              ...(props.actions ?? []),
            ]
          : props.actions
      }
      overflowMenu={mergedTrailingEllipsisMenu}
      leadingMenus={menuView?.length ? <>{menuView}</> : undefined}
      trailingSlotCount={(renderedMenus?.length ?? 0) + (props.trailing ? 1 : 0)}
      trailing={props.trailing}
    />
  );
  return (
    <>
      {options}
      {search ? (
        <View>
          <View
            pointerEvents={searching ? "none" : "auto"}
            accessibilityElementsHidden={searching}
            importantForAccessibility={searching ? "no-hide-descendants" : "auto"}
            style={{ opacity: searching ? 0 : 1 }}
          >
            {header}
          </View>
          {searching ? (
            <View
              ref={setSearchHeaderRef}
              onLayout={measureSearchHeaderInsets}
              className="absolute inset-0 bg-header"
              // Match Material TopAppBar's navigation inset and respect landscape display cutouts.
              style={{
                paddingTop,
                paddingBottom,
                paddingLeft: 4 + searchInsetLeft,
                paddingRight: 4 + searchInsetRight,
              }}
            >
              <View className="flex-1 flex-row items-center gap-1">
                <ScreenHeaderButton
                  accessibilityLabel={search.closeAccessibilityLabel ?? "Close search"}
                  icon="arrow.left"
                  onPress={closeSearch}
                />
                <SearchField
                  inputRef={inputRef}
                  accessibilityLabel={search.placeholder}
                  clearAccessibilityLabel={search.clearAccessibilityLabel ?? "Clear search"}
                  placeholder={search.placeholder}
                  value={search.value}
                  onChangeText={search.onChangeText}
                />
              </View>
            </View>
          ) : null}
        </View>
      ) : (
        header
      )}
    </>
  );
}
