// The [data-v1] boundary every lifted v1 surface renders inside: v1 tokens, base text and preflight apply only here
// (postcss.config.js). Portals without a container go to the matching [data-v1-portal] root (seam/base-ui).
import type { HTMLAttributes, RefAttributes } from "react";
import "./index.css";
import "./lift-entry.css";
import { V1I18n } from "./i18n.tsx";
import { installV1ContextMenuPortal } from "./contextMenuPortal.ts";

// v1's DOM context menu draws inside the v1 CSS scope (contextMenuPortal.ts).
installV1ContextMenuPortal();

export function V1Boundary(props: HTMLAttributes<HTMLDivElement> & RefAttributes<HTMLDivElement>) {
  const { children, ...rest } = props;
  return <div data-v1="" {...rest}><V1I18n>{children}</V1I18n></div>;
}
