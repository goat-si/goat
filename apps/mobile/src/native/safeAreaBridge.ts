import type { ReactNode } from "react";

export interface NativeSafeAreaInsets {
  readonly top: number;
  readonly right: number;
  readonly bottom: number;
  readonly left: number;
}

const ZERO_INSETS: NativeSafeAreaInsets = { top: 0, right: 0, bottom: 0, left: 0 };

export function useNativeSafeAreaInsets(): NativeSafeAreaInsets {
  return ZERO_INSETS;
}

export function NativeSafeAreaInsetsProvider(props: {
  readonly value: NativeSafeAreaInsets;
  readonly children: ReactNode;
}): ReactNode {
  return props.children;
}
