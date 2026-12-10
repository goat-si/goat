import type { OrchestrationV2TurnItem } from "@goat/contracts";
import type { ProviderErrorItem } from "@goat2/client/work-log";

// Moved to @goat2/client (Cut 3A); v1 callers keep this path.
export { providerErrorPresentation } from "@goat2/client/work-log";

// Fail typecheck when v1's error item stops fitting the client's structural input.
type Assert<T extends true> = T;
export type ProviderErrorItemFitsClient = Assert<
  Extract<OrchestrationV2TurnItem, { readonly type: "error" }> extends ProviderErrorItem
    ? true
    : false
>;
