import type { ReactNode } from "react";

export function useNativeHeaderHeightContext(): number | undefined {
  return undefined;
}

export function NativeHeaderHeightProvider(props: {
  readonly value: number | undefined;
  readonly children: ReactNode;
}): ReactNode {
  return props.children;
}
