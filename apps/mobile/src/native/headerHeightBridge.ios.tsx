import { HeaderHeightContext } from "@react-navigation/elements";
import { use, type ReactNode } from "react";

export function useNativeHeaderHeightContext(): number | undefined {
  return use(HeaderHeightContext);
}

export function NativeHeaderHeightProvider(props: {
  readonly value: number | undefined;
  readonly children: ReactNode;
}): ReactNode {
  return <HeaderHeightContext value={props.value}>{props.children}</HeaderHeightContext>;
}
