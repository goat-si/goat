import { AppActivityIndicator } from "./AppActivityIndicator";
import { Column, Row, Text as NativeText, RNHostView } from "@expo/ui/jetpack-compose";
import { weight } from "@expo/ui/jetpack-compose/modifiers";
import { use, useState, type ReactNode } from "react";
import { useWindowDimensions, View } from "react-native";

import type { AppSymbolName } from "./AppSymbol";
import type { AppBarMenu } from "./AppBar.types";
import { NativeAppBar } from "./NativeAppBar.android";
import { IconButton } from "./IconButton";
import { AndroidAnchoredMenu } from "./AndroidAnchoredMenu";
import {
  mergeAndroidHeaderOverflowMenu,
  splitAndroidHeaderActions,
} from "./headerMenu.android";
import { useScaledTextRole } from "../../features/settings/appearance/useScaledTextRole";
import { WorkspaceSettledContentWidthContext } from "../../features/layout/workspace-content-width";
import { useSafeGT } from "../../i18n/safeGT";
import { useToolbarLayout } from "./useToolbarLayout";
import { useControlTheme } from "./useControlTheme";
import { RoutedFormSheetContext } from "./RoutedFormSheetContext";

export interface AndroidHeaderAction {
  readonly accessibilityLabel: string;
  readonly icon: AppSymbolName;
  readonly onPress: () => void;
  readonly disabled?: boolean;
  readonly loading?: boolean;
  readonly selected?: boolean;
  readonly subtitle?: string;
  readonly destructive?: boolean;
  readonly iconScale?: number;
  readonly overflowOnly?: boolean;
}

export function AndroidHeaderIconButton(props: {
  readonly accessibilityLabel: string;
  readonly icon: AppSymbolName;
  readonly onPress?: () => void;
  readonly disabled?: boolean;
  readonly selected?: boolean;
  readonly iconScale?: number;
  readonly compact?: boolean;
}) {
  return <IconButton {...props} tintColorClassName="accent-header-foreground" />;
}

export function AndroidScreenHeader(props: {
  readonly title: string;
  readonly titleContent?: ReactNode;
  readonly subtitle?: string | null;
  readonly actions?: ReadonlyArray<AndroidHeaderAction>;
  readonly overflowMenu?: AppBarMenu;
  readonly leadingMenus?: ReactNode;
  readonly leading?: ReactNode;
  readonly trailing?: ReactNode;
  readonly trailingSlotCount?: number;
  readonly onBack?: () => void;
  readonly embedded?: boolean;
  readonly hideBottomBorder?: boolean;
  /** One row with the subtitle after the title, for screens short on height. */
  readonly compact?: boolean;
}) {
  const gt = useSafeGT();
  const { colors } = useControlTheme();
  const titleTypography = useScaledTextRole("headline");
  const subtitleTypography = useScaledTextRole("label");
  const inFormSheet = use(RoutedFormSheetContext);
  const settledContentWidth = use(WorkspaceSettledContentWidthContext);
  const { width: windowWidth, fontScale } = useWindowDimensions();
  const { paddingTop, paddingBottom } = useToolbarLayout(props.embedded || inFormSheet);
  const leadingSlotCount = (props.onBack ? 1 : 0) + (props.leading ? 1 : 0);
  const trailingSlots =
    (props.trailingSlotCount ?? (props.trailing ? 1 : 0)) + (props.overflowMenu ? 1 : 0);
  const initialWidth =
    settledContentWidth !== null
      ? settledContentWidth
      : !props.embedded && !inFormSheet
        ? windowWidth
        : 0;
  const [measuredWidth, setMeasuredWidth] = useState(initialWidth);
  const effectiveMeasuredWidth = measuredWidth > 0 ? measuredWidth : initialWidth;
  const headerActions = props.actions ?? [];
  const { visibleActions, overflowActions } = splitAndroidHeaderActions(headerActions, {
    width: effectiveMeasuredWidth,
    leadingSlotCount,
    trailingSlotCount: trailingSlots,
    fontScale,
  });
  const mergedOverflow =
    overflowActions.length > 0 || props.overflowMenu
      ? mergeAndroidHeaderOverflowMenu(overflowActions, props.overflowMenu)
      : null;

  return (
    <View
      onLayout={(event) => {
        const nextWidth = event.nativeEvent.layout.width;
        setMeasuredWidth((previous) => {
          const prevVisible = splitAndroidHeaderActions(headerActions, {
            width: previous > 0 ? previous : initialWidth,
            leadingSlotCount,
            trailingSlotCount: trailingSlots,
            fontScale,
          }).visibleActions.length;
          const nextVisible = splitAndroidHeaderActions(headerActions, {
            width: nextWidth,
            leadingSlotCount,
            trailingSlotCount: trailingSlots,
            fontScale,
          }).visibleActions.length;
          return prevVisible === nextVisible && previous > 0 ? previous : nextWidth;
        });
      }}
      className="border-b border-header-border bg-header"
      style={{
        paddingTop,
        paddingBottom,
        borderBottomWidth: props.hideBottomBorder ? 0 : undefined,
      }}
    >
      <NativeAppBar
        singleLine={props.compact}
        navigationIcon={
          props.onBack || props.leading ? (
            <View collapsable={false} className="flex-row items-center">
              {props.onBack ? (
                <IconButton
                  accessibilityLabel={gt("Navigate up")}
                  icon="arrow.left"
                  tintColorClassName="accent-header-foreground"
                  onPress={props.onBack}
                />
              ) : null}

              {props.leading}
            </View>
          ) : undefined
        }
        title={
          props.titleContent ? (
            <RNHostView matchContents={{ vertical: true }}>
              <View collapsable={false}>{props.titleContent}</View>
            </RNHostView>
          ) : !props.subtitle ? (
            <NativeText
              color={colors["--color-header-foreground"]}
              maxLines={1}
              overflow="ellipsis"
              style={titleTypography}
            >
              {props.title}
            </NativeText>
          ) : props.compact ? (
            <Row verticalAlignment="center" horizontalArrangement={{ spacedBy: 8 }}>
              <NativeText
                color={colors["--color-header-foreground"]}
                maxLines={1}
                overflow="ellipsis"
                style={titleTypography}
              >
                {props.title}
              </NativeText>
              <NativeText
                color={colors["--color-foreground-muted"]}
                maxLines={1}
                overflow="ellipsis"
                style={subtitleTypography}
                modifiers={[weight(1)]}
              >
                {props.subtitle}
              </NativeText>
            </Row>
          ) : (
            <Column>
              <NativeText
                color={colors["--color-header-foreground"]}
                maxLines={1}
                overflow="ellipsis"
                style={titleTypography}
              >
                {props.title}
              </NativeText>
              {props.subtitle ? (
                <NativeText
                  color={colors["--color-foreground-muted"]}
                  maxLines={1}
                  overflow="ellipsis"
                  style={subtitleTypography}
                >
                  {props.subtitle}
                </NativeText>
              ) : null}
            </Column>
          )
        }
        actions={
          visibleActions.length > 0 ||
          props.leadingMenus ||
          mergedOverflow !== null ||
          props.trailing ? (
            <View collapsable={false} className="flex-row items-center">
              {visibleActions.map((action) =>
                action.loading ? (
                  <View
                    key={action.accessibilityLabel}
                    accessibilityLabel={action.accessibilityLabel}
                    className="size-12 items-center justify-center"
                  >
                    <AppActivityIndicator colorClassName="accent-header-foreground" />
                  </View>
                ) : (
                  <AndroidHeaderIconButton
                    key={action.accessibilityLabel}
                    accessibilityLabel={action.accessibilityLabel}
                    disabled={action.disabled}
                    selected={action.selected}
                    icon={action.icon}
                    iconScale={action.iconScale}
                    onPress={action.onPress}
                  />
                ),
              )}
              {props.leadingMenus}
              {mergedOverflow !== null ? (
                <AndroidAnchoredMenu
                  actions={mergedOverflow.actions}
                  title={mergedOverflow.title}
                  onPressAction={({ nativeEvent }) => mergedOverflow.dispatch(nativeEvent.event)}
                >
                  {(open) => (
                    <IconButton
                      accessibilityLabel={mergedOverflow.accessibilityLabel}
                      icon={mergedOverflow.icon}
                      tintColorClassName="accent-header-foreground"
                      onPress={open}
                    />
                  )}
                </AndroidAnchoredMenu>
              ) : null}
              {props.trailing}
            </View>
          ) : undefined
        }
      />
    </View>
  );
}

export function AndroidSheetHeader(
  props: Omit<Parameters<typeof AndroidScreenHeader>[0], "embedded">,
) {
  return <AndroidScreenHeader {...props} embedded />;
}
