import { useMemo, type ComponentType } from "react";
import type { NativeSyntheticEvent, StyleProp, ViewStyle } from "react-native";

import type {
  RosterActionEvent,
  RosterFirstPopulatedEvent,
  RosterModel,
  RosterUnsupportedEvent,
} from "./contract.ts";

/** The native roster's Expo module and view name (ios/GoatBotRosterModule.swift, android GoatBotRosterModule.kt). */
export const GOAT_BOT_ROSTER = "GoatBotRoster";

interface ExpoGlobalWithViewConfig {
  readonly expo?: {
    readonly modules?: Readonly<Record<string, unknown>>;
    getViewConfig?: (moduleName: string, viewName?: string) => unknown;
  };
}

interface NativeProps {
  readonly modelJson: string;
  readonly style?: StyleProp<ViewStyle>;
  readonly onRosterAction?: (event: NativeSyntheticEvent<RosterActionEvent>) => void;
  readonly onFirstPopulatedDisplay?: (event: NativeSyntheticEvent<RosterFirstPopulatedEvent>) => void;
  readonly onUnsupported?: (event: NativeSyntheticEvent<RosterUnsupportedEvent>) => void;
}

let linked: boolean | null = null;
let nativeView: ComponentType<NativeProps> | null = null;

/**
 * The native roster is in this binary (checked once per process): its module and its view config. Expo Go,
 * web, unit tests and binaries built before the module keep the React Native list. Reads Expo's global, so
 * importing this file never loads the expo package (Node tests do not mock it).
 */
export function goatBotRosterLinked(): boolean {
  if (linked !== null) return linked;
  const expo = (globalThis as typeof globalThis & ExpoGlobalWithViewConfig).expo;
  linked = expo?.modules?.[GOAT_BOT_ROSTER] != null && expo.getViewConfig?.(GOAT_BOT_ROSTER) != null;
  return linked;
}

/** Resolved on first use, never at import, so the startup module graph stays as it was. */
function resolveNativeView(): ComponentType<NativeProps> {
  nativeView ??= (require("expo") as typeof import("expo")).requireNativeView<NativeProps>(GOAT_BOT_ROSTER);
  return nativeView;
}

export interface GoatBotRosterViewProps {
  readonly model: RosterModel;
  /** The estimated height; the view replaces it with its measured height. */
  readonly estimatedHeight: number;
  readonly onAction: (action: RosterActionEvent) => void;
  readonly onFirstPopulatedDisplay?: (event: RosterFirstPopulatedEvent) => void;
  readonly onUnsupported: (event: RosterUnsupportedEvent) => void;
  readonly testID?: string;
}

/** Draws the Bot Home pinned grid and bot rows natively. Only call it when goatBotRosterLinked() is true. */
export function GoatBotRosterView(props: GoatBotRosterViewProps) {
  const Native = resolveNativeView();
  const { model, onAction, onFirstPopulatedDisplay, onUnsupported } = props;
  const modelJson = useMemo(() => JSON.stringify(model), [model]);
  return (
    <Native
      modelJson={modelJson}
      style={{ height: props.estimatedHeight }}
      onRosterAction={(event) => onAction(event.nativeEvent)}
      onFirstPopulatedDisplay={(event) => onFirstPopulatedDisplay?.(event.nativeEvent)}
      onUnsupported={(event) => onUnsupported(event.nativeEvent)}
    />
  );
}
