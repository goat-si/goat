// Moved to @goat2/client (Cut 3E): terminal-labels; v1 callers keep this path.
export * from "@goat2/client/terminal-labels";

import type { TerminalSummary } from "@goat2/contracts";
import type { resolveTerminalSessionLabel } from "@goat2/client/terminal-labels";
type Assert<T extends true> = T;
export type ContractFitsClient = Assert<
  TerminalSummary extends NonNullable<Parameters<typeof resolveTerminalSessionLabel>[1]>
    ? true
    : false
>;
