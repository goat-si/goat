import type { GoatMcpToolSummaryAction as V1Action } from "@goat2/shared/goatMcpToolPresentation";
import type { GoatMcpToolSummaryAction as ClientAction } from "@goat2/client/work-log";

// Moved to @goat2/client (Cut 3A); v1 callers keep this path.
export {
  goatToolResultIndicatesFailure,
  summarizeGoatToolCalls,
  type GoatToolSummaryCall,
} from "@goat2/client/work-log";

// Fail typecheck when v1's tool definitions name a summary action the client does not know, or the reverse.
type Assert<T extends true> = T;
export type GoatToolSummaryActionMatchesClient = Assert<
  [V1Action] extends [ClientAction] ? ([ClientAction] extends [V1Action] ? true : false) : false
>;
