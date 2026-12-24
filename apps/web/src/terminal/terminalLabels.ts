// Terminal tab labels for the GOAT 2 right panel's terminal close. Same rules and output as GOAT 1's
// packages/shared/src/terminalLabels.ts (getTerminalLabel, resolveTerminalSessionLabel), kept local so the seam
// does not reach into the lifted v1 packages. TerminalLabelSource matches Pick<TerminalSummary, "label"> in @goat2/contracts.

import type { useWebT } from "../i18n/index.ts";

export type TerminalLabelSource = { readonly label: string };

function terminalNumber(terminalId: string): string | undefined {
  return /^term(?:inal)?-(\d+)(?:-[\da-f]{8}(?:-[\da-f]{4}){3}-[\da-f]{12})?$/i.exec(
    terminalId,
  )?.[1];
}

export function getTerminalLabel(terminalId: string): string {
  const numericSuffix = terminalNumber(terminalId);
  if (numericSuffix) {
    return `Terminal ${numericSuffix}`;
  }

  return terminalId;
}

/** A label as the interface shows it: the default "Terminal 2" in the interface language, any other name as it is. */
export function terminalDisplayLabel(label: string, t: ReturnType<typeof useWebT>): string {
  if (label === "Terminal") return t("mux.pane.terminal");
  const number = /^Terminal (\d+)$/.exec(label)?.[1];
  return number ? t("rightPanel.terminalNumber", { number }) : label;
}

export function resolveTerminalSessionLabel(
  terminalId: string,
  summary: TerminalLabelSource | null | undefined,
): string {
  const trimmed = summary?.label?.trim();
  if (trimmed && trimmed.length > 0) {
    return trimmed;
  }
  return getTerminalLabel(terminalId);
}
