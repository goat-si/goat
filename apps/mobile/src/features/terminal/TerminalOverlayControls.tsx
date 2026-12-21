import { Platform, Pressable, View } from "react-native";
import { KeyboardController, KeyboardStickyView } from "react-native-keyboard-controller";

import {
  ComposerToolbarButton,
  ComposerToolbarRow,
  ComposerToolbarScroller,
} from "../../components/ComposerToolbar";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { GlassSurface } from "../../components/ui/GlassSurface";
import { IconButton } from "../../components/ui/IconButton";
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import {
  TERMINAL_NAVIGATION_KEYS,
  TERMINAL_SHIFT_KEYS,
  type HostPlatform,
  type PendingModifier,
} from "./terminalInput";
import type { TerminalTheme } from "./terminalTheme";
import type { TerminalGridSize } from "./terminalUiState";

export type TerminalToolbarAction =
  | {
      readonly kind: "send";
      readonly key: string;
      readonly label: string;
      readonly data: string;
      readonly accessibilityLabel?: string;
    }
  | { readonly kind: "clear"; readonly key: string; readonly label: string }
  | { readonly kind: "paste"; readonly key: string; readonly label: string }
  | { readonly kind: "compose"; readonly key: string; readonly label: string }
  | { readonly kind: "browse"; readonly key: string; readonly label: string }
  | {
      readonly kind: "modifier";
      readonly key: string;
      readonly label: string;
      readonly modifier: PendingModifier;
    };

export function buildTerminalToolbarActions(
  hostPlatform: HostPlatform,
  gt: SafeGTFn,
): ReadonlyArray<TerminalToolbarAction> {
  const modifierActions: ReadonlyArray<TerminalToolbarAction> =
    hostPlatform === "mac"
      ? [
          { kind: "modifier", key: "cmd", label: "cmd", modifier: "meta" },
          { kind: "modifier", key: "ctrl", label: "ctrl", modifier: "ctrl" },
        ]
      : [
          { kind: "modifier", key: "ctrl", label: "ctrl", modifier: "ctrl" },
          { kind: "modifier", key: "alt", label: "alt", modifier: "meta" },
        ];

  return [
    { kind: "send", key: "up", label: "↑", data: "\u001b[A" },
    { kind: "send", key: "down", label: "↓", data: "\u001b[B" },
    { kind: "send", key: "left", label: "←", data: "\u001b[D" },
    { kind: "send", key: "right", label: "→", data: "\u001b[C" },
    { kind: "send", key: "esc", label: "esc", data: "\u001b" },
    ...modifierActions,
    { kind: "send", key: "tab", label: "tab", data: "\t" },
    { kind: "paste", key: "paste", label: gt("paste") },
    { kind: "clear", key: "clear", label: gt("clear") },
    { kind: "send", key: "tilde", label: "~", data: "~" },
    { kind: "send", key: "pipe", label: "|", data: "|" },
    { kind: "send", key: "slash", label: "/", data: "/" },
    { kind: "send", key: "dash", label: "-", data: "-" },
    // Appended so the keys people already reach for keep their places in the bar.
    ...TERMINAL_NAVIGATION_KEYS.map((key) => ({ kind: "send" as const, ...key })),
    {
      kind: "send",
      ...TERMINAL_SHIFT_KEYS[0],
      accessibilityLabel: gt("Shift+Tab"),
    },
    {
      kind: "send",
      ...TERMINAL_SHIFT_KEYS[1],
      accessibilityLabel: gt("Shift+Left"),
    },
    { kind: "compose", key: "compose", label: gt("compose") },
    { kind: "browse", key: "browse", label: gt("browse") },
  ];
}

export function TerminalViewportStatusPills(props: {
  readonly reconnecting: boolean;
  readonly queuedInputCount: number;
  readonly showFitPill: boolean;
  readonly localFittedGrid: TerminalGridSize | null;
  readonly terminalTheme: TerminalTheme;
  readonly onFit: () => void;
}) {
  const gt = useSafeGT();
  const { terminalTheme, localFittedGrid } = props;
  if (!props.reconnecting && (!props.showFitPill || localFittedGrid === null)) {
    return null;
  }

  return (
    <View
      pointerEvents="box-none"
      style={{
        position: "absolute",
        top: 8,
        left: 12,
        right: 12,
        flexDirection: "row",
        alignItems: "center",
        justifyContent: "space-between",
        gap: 8,
      }}
    >
      {props.reconnecting ? (
        <View
          testID="terminal-reconnecting-pill"
          style={{
            flexDirection: "row",
            alignItems: "center",
            gap: 6,
            paddingHorizontal: 10,
            paddingVertical: 6,
            borderRadius: 999,
            borderWidth: 1,
            borderColor: terminalTheme.border,
            backgroundColor: terminalTheme.background,
          }}
        >
          <SymbolView
            name="arrow.clockwise"
            size={12}
            tintColor={terminalTheme.mutedForeground}
            type="monochrome"
          />
          <Text
            style={{
              color: terminalTheme.foreground,
              fontSize: 12,
              fontVariant: ["tabular-nums"],
            }}
          >
            {props.queuedInputCount > 0
              ? gt("Reconnecting… ({count} queued)", { count: props.queuedInputCount })
              : gt("Reconnecting…")}
          </Text>
        </View>
      ) : (
        <View />
      )}
      {props.showFitPill && localFittedGrid !== null ? (
        <Pressable
          testID="terminal-fit-pill"
          accessibilityRole="button"
          accessibilityLabel={gt("Tap to fit ({cols}×{rows})", {
            cols: localFittedGrid.cols,
            rows: localFittedGrid.rows,
          })}
          hitSlop={6}
          onPress={props.onFit}
          style={({ pressed }) => ({
            minHeight: 36,
            flexDirection: "row",
            alignItems: "center",
            gap: 6,
            paddingHorizontal: 12,
            paddingVertical: 6,
            borderRadius: 999,
            borderWidth: 1,
            borderColor: terminalTheme.border,
            backgroundColor: terminalTheme.background,
            opacity: pressed ? 0.72 : 1,
          })}
        >
          <SymbolView
            name="rectangle.and.arrow.up.right.and.arrow.down.left"
            size={13}
            tintColor={terminalTheme.foreground}
            type="monochrome"
          />
          <Text
            style={{
              color: terminalTheme.foreground,
              fontSize: 12,
              fontWeight: "500",
              fontVariant: ["tabular-nums"],
            }}
          >
            {gt("Tap to fit ({cols}×{rows})", {
              cols: localFittedGrid.cols,
              rows: localFittedGrid.rows,
            })}
          </Text>
        </Pressable>
      ) : null}
    </View>
  );
}

export function TerminalBottomControls(props: {
  readonly browseMode: boolean;
  readonly composeOpen: boolean;
  readonly canOperateTerminal: boolean;
  readonly isRunning: boolean;
  readonly hasNativeSurface: boolean;
  readonly isKeyboardVisible: boolean;
  readonly isAccessoryVisible: boolean;
  readonly accessoryHeight: number;
  readonly bottomInset: number;
  readonly pendingModifier: PendingModifier | null;
  readonly toolbarActions: ReadonlyArray<TerminalToolbarAction>;
  readonly terminalTheme: TerminalTheme;
  readonly onExitBrowseMode: () => void;
  readonly onOpenCompose: () => void;
  readonly onRequestCapture: () => void;
  readonly onToolbarActionPress: (action: TerminalToolbarAction) => void;
  readonly onDismissKeyboard: () => void;
  readonly onShowKeyboard: () => void;
}) {
  const gt = useSafeGT();
  const { terminalTheme } = props;

  return (
    <>
      {props.browseMode && props.canOperateTerminal ? (
        <View
          testID="terminal-browse-bar"
          style={{
            minHeight: 56,
            flexDirection: "row",
            alignItems: "center",
            gap: 10,
            paddingHorizontal: 14,
            paddingVertical: 8,
            borderTopWidth: 1,
            borderTopColor: terminalTheme.border,
            backgroundColor: terminalTheme.background,
          }}
        >
          <SymbolView
            name="eye"
            size={16}
            tintColor={terminalTheme.mutedForeground}
            type="monochrome"
          />
          <View style={{ flex: 1, minWidth: 0 }}>
            <Text
              numberOfLines={1}
              style={{ color: terminalTheme.foreground, fontSize: 13, fontWeight: "600" }}
            >
              {gt("Browse mode")}
            </Text>
            <Text
              numberOfLines={1}
              style={{ color: terminalTheme.mutedForeground, fontSize: 12 }}
            >
              {gt("Scroll and inspect without typing")}
            </Text>
          </View>
          {props.hasNativeSurface ? (
            <Button
              label={gt("Attach output")}
              tone="secondary"
              compact
              onPress={props.onRequestCapture}
            />
          ) : null}
          <Button
            label={gt("Type")}
            tone="primary"
            compact
            onPress={props.onExitBrowseMode}
          />
        </View>
      ) : Platform.OS === "android" && !props.isKeyboardVisible ? (
        <View className="min-h-14 flex-row items-center gap-2 bg-card-alt px-2">
          {props.hasNativeSurface ? (
            <Button label={gt("Attach output")} tone="text" onPress={props.onRequestCapture} />
          ) : null}
          {props.canOperateTerminal && props.isRunning ? (
            <Button label={gt("Compose")} tone="text" onPress={props.onOpenCompose} />
          ) : null}
          <View className="flex-1" />
          <IconButton
            accessibilityLabel={gt("Show keyboard")}
            disabled={!props.canOperateTerminal}
            icon="keyboard"
            onPress={props.onShowKeyboard}
          />
        </View>
      ) : Platform.OS !== "android" && !props.isKeyboardVisible ? (
        <View className="flex-row items-center gap-2 px-3 py-1">
          {props.hasNativeSurface ? (
            <Pressable
              accessibilityRole="button"
              onPress={() => {
                void KeyboardController.dismiss();
                props.onRequestCapture();
              }}
              className="min-h-[44px] justify-center px-2 py-2"
            >
              <Text style={{ color: terminalTheme.foreground, fontSize: 13 }}>
                {gt("Attach visible output")}
              </Text>
            </Pressable>
          ) : null}
          {props.canOperateTerminal && props.isRunning ? (
            <Pressable
              testID="terminal-compose-open"
              accessibilityRole="button"
              onPress={props.onOpenCompose}
              className="min-h-[44px] flex-row items-center gap-1.5 px-2 py-2"
            >
              <SymbolView
                name="square.and.pencil"
                size={14}
                tintColor={terminalTheme.foreground}
                type="monochrome"
              />
              <Text style={{ color: terminalTheme.foreground, fontSize: 13 }}>
                {gt("Compose")}
              </Text>
            </Pressable>
          ) : null}
        </View>
      ) : null}

      {props.isAccessoryVisible ? (
        <KeyboardStickyView
          style={{ position: "absolute", bottom: 0, left: 0, right: 0 }}
          offset={{ closed: 0, opened: 0 }}
        >
          <View
            className="border-t"
            style={{
              backgroundColor: terminalTheme.background,
              borderTopColor: terminalTheme.border,
              minHeight: props.accessoryHeight,
            }}
          >
            <ComposerToolbarRow paddingBottom={4} paddingHorizontal={8} paddingTop={4}>
              <ComposerToolbarScroller
                contentPaddingRight={2}
                fadeOpaque={terminalTheme.background}
                fadeTransparent={`${terminalTheme.background}00`}
              >
                {props.toolbarActions.map((action) => {
                  const active =
                    action.kind === "modifier" && props.pendingModifier === action.modifier;

                  return (
                    <ComposerToolbarButton
                      key={action.key}
                      accessibilityLabel={
                        action.kind === "send" ? action.accessibilityLabel : undefined
                      }
                      active={active}
                      label={action.label}
                      maxWidth={120}
                      minWidth={action.label.length > 1 ? 56 : 44}
                      onPress={() => props.onToolbarActionPress(action)}
                      showChevron={false}
                      textTransform={
                        action.kind === "modifier" || action.kind === "clear"
                          ? "uppercase"
                          : "none"
                      }
                    />
                  );
                })}
              </ComposerToolbarScroller>
              <ComposerToolbarButton
                accessibilityLabel={gt("Dismiss keyboard")}
                icon={{ ios: "keyboard.chevron.compact.down", android: "keyboard_hide" }}
                onPress={props.onDismissKeyboard}
                showChevron={false}
              />
            </ComposerToolbarRow>
          </View>
        </KeyboardStickyView>
      ) : props.canOperateTerminal &&
        !props.browseMode &&
        !props.composeOpen &&
        !props.isKeyboardVisible &&
        Platform.OS !== "android" ? (
        <Pressable
          accessibilityLabel={gt("Show keyboard")}
          accessibilityRole="button"
          onPress={props.onShowKeyboard}
          style={({ pressed }) => ({
            bottom: props.bottomInset + 16,
            borderRadius: 28,
            opacity: pressed ? 0.72 : 1,
            position: "absolute",
            right: 16,
          })}
        >
          <GlassSurface
            chrome="none"
            fallbackColor={terminalTheme.background}
            glassEffectStyle="regular"
            tintColor="transparent"
            style={{
              alignItems: "center",
              borderRadius: 24,
              height: 48,
              justifyContent: "center",
              width: 48,
            }}
            pointerEvents="none"
          >
            <SymbolView
              name={{ ios: "keyboard", android: "keyboard" }}
              size={20}
              tintColor={terminalTheme.foreground}
              type="monochrome"
            />
          </GlassSurface>
        </Pressable>
      ) : null}
    </>
  );
}
