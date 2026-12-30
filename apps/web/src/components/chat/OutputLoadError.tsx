import { useWebT } from "../../i18n/index.ts";
// Older runs may have neither a blob nor an engine copy. Treat not_available as missing history
// and reserve the error treatment for failed reads.
export const OUTPUT_NOT_KEPT = "This run's output wasn't kept.";
export const OUTPUT_EMPTY = "No output.";
export const OUTPUT_OMITTED_TOO_LARGE = "Output exceeded the size limit and was not kept.";
export const OUTPUT_OMITTED_DISK_PRESSURE = "Output could not be saved because the host disk is full.";

export function OutputLoadError(props: { readonly error: unknown }) {
  const t = useWebT();
  if (props.error === OUTPUT_EMPTY) return <div data-output-empty="" className="text-muted-foreground italic">{t("chat.noOutput")}</div>;
  if (props.error === OUTPUT_OMITTED_TOO_LARGE) return <div data-output-not-kept="size_limit" className="text-muted-foreground italic">{t("chat.outputOmittedTooLarge")}</div>;
  if (props.error === OUTPUT_OMITTED_DISK_PRESSURE) return <div data-output-not-kept="disk_pressure" className="text-muted-foreground italic">{t("chat.outputOmittedDiskPressure")}</div>;
  if (props.error === OUTPUT_NOT_KEPT) return <div data-output-not-kept="" className="text-muted-foreground italic">{t("chat.outputNotKept")}</div>;
  return <div className="text-destructive">{t("chat.outputLoadError", { error: String(props.error) })}</div>;
}
