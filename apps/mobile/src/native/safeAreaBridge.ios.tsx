import type { ReactNode } from "react";
import { SafeAreaInsetsContext, useSafeAreaInsets } from "react-native-safe-area-context";

export interface NativeSafeAreaInsets {
  readonly top: number;
  readonly right: number;
  readonly bottom: number;
  readonly left: number;
}

export function useNativeSafeAreaInsets(): NativeSafeAreaInsets {
  return useSafeAreaInsets();
}

export function NativeSafeAreaInsetsProvider(props: {
  readonly value: NativeSafeAreaInsets;
  readonly children: ReactNode;
}): ReactNode {
  return <SafeAreaInsetsContext value={props.value}>{props.children}</SafeAreaInsetsContext>;
}
