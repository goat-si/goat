import { useWebT } from "../../../../i18n/index.ts";
// GOAT 2 seam (lane F, owner P1 2026-12-01): how v1's output panels (CommandOutputPanel.tsx:52, V2ItemInspector.tsx:257
// @916b5ccc1b2) show a failed output read. A real failure keeps v1's red "Couldn't load output: <reason>" line, as is.
// Output an older run never kept (the host answers not_available: no blob in the log and no engine copy; before the
// 2026-12-01 data rule the host stripped tool output without keeping it) is not a failure of this read, so it gets a calm
// muted line in v1's "No output." style instead of the red box.
export const OUTPUT_NOT_KEPT = "This run's output wasn't kept.";

export function OutputLoadError(props: { readonly error: unknown }) {
  const t = useWebT();
  if (props.error === OUTPUT_NOT_KEPT) return <div data-output-not-kept="" className="text-muted-foreground italic">{t("chat.outputNotKept")}</div>;
  return <div className="text-destructive">{t("chat.outputLoadError", { error: String(props.error) })}</div>;
}
