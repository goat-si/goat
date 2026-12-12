import type {
  OrchestrationV2ProviderFailureClass,
  OrchestrationV2TurnItem,
  OrchestrationV2TurnItemStatus,
} from "@goat2/contracts";
import type {
  ProviderErrorItem,
  ProviderErrorItemStatus,
  ProviderFailureClass,
} from "@goat2/client/work-log";

// Moved to @goat2/client (Cut 3A); v1 callers keep this path.
export { providerErrorPresentation } from "@goat2/client/work-log";

// Fail typecheck when v1's error item and the client's structural copy drift apart.
type Assert<T extends true> = T;
type Same<A, B> = [A] extends [B] ? ([B] extends [A] ? true : false) : false;
export type ProviderErrorItemFitsClient = Assert<
  Extract<OrchestrationV2TurnItem, { readonly type: "error" }> extends ProviderErrorItem
    ? true
    : false
>;
export type ProviderErrorStatusMatchesClient = Assert<
  Same<OrchestrationV2TurnItemStatus, ProviderErrorItemStatus>
>;
export type ProviderFailureClassMatchesClient = Assert<
  Same<OrchestrationV2ProviderFailureClass, ProviderFailureClass>
>;
