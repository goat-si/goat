import { useWebT } from "../i18n/index.ts";

export function RouteSuspenseFallback() {
  const t = useWebT();
  return <div role="status" style={{ flex: 1, display: "grid", placeItems: "center", color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 13 }}>{t("app.loading")}</div>;
}
