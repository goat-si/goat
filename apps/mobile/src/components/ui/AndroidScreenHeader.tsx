import { AppActivityIndicator } from "./AppActivityIndicator";
import { Column, Row, Text as NativeText, RNHostView } from "@expo/ui/jetpack-compose";
import { weight } from "@expo/ui/jetpack-compose/modifiers";
import { use, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { useWindowDimensions, View } from "react-native";

import type { AppSymbolName } from "./AppSymbol";
import type { AppBarMenu } from "./AppBar.types";
import { NativeAppBar } from "./NativeAppBar.android";
import { IconButton } from "./IconButton";
import { AndroidAnchoredMenu } from "./AndroidAnchoredMenu";
import { useAndroidHeaderHorizontalInsets } from "./androidHeaderInsets.android";
import {
  mergeAndroidHeaderOverflowMenu,
  resolveAndroidHeaderDirectActionLimit,
  splitAndroidHeaderActions,
} from "./headerMenu.android";
import { useScaledTextRole } from "../../features/settings/appearance/useScaledTextRole";
import { WorkspaceSettledContentWidthContext } from "../../features/layout/workspace-content-width";
import { useSafeGT } from "../../i18n/safeGT";
import { useAndroidControlSizing } from "./useAndroidControlSizing";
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
  /** True when `leading` is the split-view sidebar toggle (hidden on phones without split view). */
  readonly leadingIsSplitSidebar?: boolean;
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
  const { buttonSize } = useAndroidControlSizing();
  const slotWidth = Math.max(48, buttonSize);
  const { paddingTop, paddingBottom } = useToolbarLayout(props.embedded || inFormSheet);
  const {
    setContainerRef: setHeaderContainerRef,
    measure: measureHeaderInsets,
    left: horizontalInsetLeft,
    right: horizontalInsetRight,
  } = useAndroidHeaderHorizontalInsets({
    edgeTouchingByDefault: !props.embedded && !inFormSheet && settledContentWidth === null,
  });
  const horizontalInsetTotal = horizontalInsetLeft + horizontalInsetRight;
  const leadingVisible =
    Boolean(props.leading) && (!props.leadingIsSplitSidebar || settledContentWidth !== null);
  const leadingSlotCount = (props.onBack ? 1 : 0) + (leadingVisible ? 1 : 0);
  const hasOverflowMenu = Boolean(props.overflowMenu);
  const trailingSlots =
    (props.trailingSlotCount ?? (props.trailing ? 1 : 0)) + (hasOverflowMenu ? 1 : 0);
  const initialWidth =
    settledContentWidth !== null
      ? settledContentWidth
      : !props.embedded && !inFormSheet
        ? windowWidth
        : 0;
  const [measuredWidth, setMeasuredWidth] = useState(initialWidth);
  const latestMeasuredWidthRef = useRef<number | null>(null);
  const effectiveMeasuredWidth = measuredWidth > 0 ? measuredWidth : initialWidth;
  const availableBarWidth = Math.max(0, effectiveMeasuredWidth - horizontalInsetTotal);
  const headerActions = props.actions ?? [];
  const headerActionCount = headerActions.length;
  const headerOverflowOnlyCount = headerActions.filter((action) => action.overflowOnly).length;
  const budgetForWidth = (width: number) => ({
    width: Math.max(0, width - horizontalInsetTotal),
    leadingSlotCount,
    trailingSlotCount: trailingSlots,
    fontScale,
    slotWidth,
    hasOverflowMenu,
  });
  const { visibleActions, overflowActions } = splitAndroidHeaderActions(headerActions, {
    width: availableBarWidth,
    leadingSlotCount,
    trailingSlotCount: trailingSlots,
    fontScale,
    slotWidth,
    hasOverflowMenu,
  });

  // oxlint-disable-next-line goat/react-effect-budget -- reconcile cached onLayout width when action budget inputs change
  useLayoutEffect(() => {
    const latest = latestMeasuredWidthRef.current;
    if (latest === null || latest <= 0 || latest === measuredWidth) return;
    const inlineCount = headerActionCount - headerOverflowOnlyCount;
    const shapeActions: ReadonlyArray<{ readonly overflowOnly?: boolean }> = [
      ...Array.from({ length: inlineCount }, () => ({})),
      ...Array.from({ length: headerOverflowOnlyCount }, () => ({ overflowOnly: true })),
    ];
    const currentBudget = {
      width: Math.max(0, (measuredWidth > 0 ? measuredWidth : initialWidth) - horizontalInsetTotal),
      leadingSlotCount,
      trailingSlotCount: trailingSlots,
      fontScale,
      slotWidth,
      hasOverflowMenu,
    };
    const latestBudget = {
      width: Math.max(0, latest - horizontalInsetTotal),
      leadingSlotCount,
      trailingSlotCount: trailingSlots,
      fontScale,
      slotWidth,
      hasOverflowMenu,
    };
    const currentVisible = splitAndroidHeaderActions(shapeActions, currentBudget).visibleActions.length;
    const latestVisible = splitAndroidHeaderActions(shapeActions, latestBudget).visibleActions.length;
    const currentLimit = resolveAndroidHeaderDirectActionLimit(currentBudget);
    const latestLimit = resolveAndroidHeaderDirectActionLimit(latestBudget);
    if (currentVisible !== latestVisible || currentLimit !== latestLimit) {
      setMeasuredWidth(latest);
    }
  }, [
    headerActionCount,
    headerOverflowOnlyCount,
    measuredWidth,
    initialWidth,
    horizontalInsetTotal,
    leadingSlotCount,
    trailingSlots,
    fontScale,
    slotWidth,
    hasOverflowMenu,
  ]);

  const mergedOverflow =
    overflowActions.length > 0 || props.overflowMenu
      ? mergeAndroidHeaderOverflowMenu(overflowActions, props.overflowMenu)
      : null;

  return (
    <View
      ref={setHeaderContainerRef}
      onLayout={(event) => {
        measureHeaderInsets();
        const nextWidth = event.nativeEvent.layout.width;
        if (nextWidth > 0) {
          latestMeasuredWidthRef.current = nextWidth;
        }
        setMeasuredWidth((previous) => {
          const prevWidth = previous > 0 ? previous : initialWidth;
          const prevBudget = budgetForWidth(prevWidth);
          const nextBudget = budgetForWidth(nextWidth);
          const prevVisible = splitAndroidHeaderActions(headerActions, prevBudget).visibleActions.length;
          const nextVisible = splitAndroidHeaderActions(headerActions, nextBudget).visibleActions.length;
          const prevLimit = resolveAndroidHeaderDirectActionLimit(prevBudget);
          const nextLimit = resolveAndroidHeaderDirectActionLimit(nextBudget);
          return prevVisible === nextVisible && prevLimit === nextLimit && previous > 0
            ? previous
            : nextWidth;
        });
      }}
      className="border-b border-header-border bg-header"
      style={{
        paddingTop,
        paddingBottom,
        paddingLeft: horizontalInsetLeft,
        paddingRight: horizontalInsetRight,
        borderBottomWidth: props.hideBottomBorder ? 0 : undefined,
      }}
    >
      <NativeAppBar
        singleLine={props.compact}
        navigationIcon={
          props.onBack || leadingVisible ? (
            <View collapsable={false} className="flex-row items-center">
              {props.onBack ? (
                <IconButton
                  accessibilityLabel={gt("Navigate up")}
                  icon="arrow.left"
                  tintColorClassName="accent-header-foreground"
                  onPress={props.onBack}
                />
              ) : null}

              {leadingVisible ? props.leading : null}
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
                    className="items-center justify-center"
                    style={{ width: slotWidth, height: slotWidth }}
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
