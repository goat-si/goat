import "../motion/microMotion.css";
import { useWebT } from "../i18n/index.ts";

/** The middle of a page whose chunk is on its way. The words wait a beat, so a fast load never flashes them. */
export function RouteSuspenseFallback() {
  const t = useWebT();
  return (
    <div role="status" aria-busy="true" data-route-loading="" style={{ alignItems: "center", color: "var(--fg-muted)", display: "flex", flex: 1, fontFamily: "var(--font-sans)", fontSize: 13, justifyContent: "center", lineHeight: "18px", minHeight: 0 }}>
      <span data-goat-skeleton-delay="">{t("app.loading")}</span>
    </div>
  );
}

/** Holds the sidebar's column while a page loads, so the page does not move sideways when its sidebar arrives. */
export function RouteSidebarPlaceholder({ width = "var(--goat2-sidebar-width, 236px)" }: { readonly width?: string | undefined }) {
  return <div aria-hidden="true" data-route-sidebar-loading="" style={{ backgroundColor: "var(--surface-sidebar)", boxSizing: "border-box", flexShrink: 0, height: "100%", width }} />;
}
