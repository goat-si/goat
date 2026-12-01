// Bridge (docs/PROVENANCE.md): @base-ui/react/dialog parts with Portal mounted into the v1 portal root (or the
// V1DialogPortalContainer scope: the right panel sheet, gap G32). The real package
// is imported by its file path so the alias map (which points @base-ui/react/dialog here) cannot recurse.
import { createElement, type ComponentProps } from "react";
import { Portal as RealPortal } from "../../../../node_modules/@base-ui/react/dialog/index.parts.mjs";
import { useV1DialogContainer } from "./portalRoot.ts";

export * from "../../../../node_modules/@base-ui/react/dialog/index.parts.mjs";
export function Portal(props: ComponentProps<typeof RealPortal>) {
  return createElement(RealPortal, useV1DialogContainer(props));
}
export declare namespace Portal {
  type Props = RealPortal.Props;
  type State = RealPortal.State;
}
