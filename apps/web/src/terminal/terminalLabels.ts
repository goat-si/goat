// How a terminal tab's label reads in the interface language. The labels themselves come from
// @goat2/client/terminal-labels.
import type { useWebT } from "../i18n/index.ts";

/** A label as the interface shows it: the default "Terminal 2" in the interface language, any other name as it is. */
export function terminalDisplayLabel(label: string, t: ReturnType<typeof useWebT>): string {
  if (label === "Terminal") return t("mux.pane.terminal");
  const number = /^Terminal (\d+)$/.exec(label)?.[1];
  return number ? t("rightPanel.terminalNumber", { number }) : label;
}
