// `failed` view of the approval docks: the request keeps waiting whatever happens to the toast, so closing it, or its time running
// out, fetches the dock again as Try again does. A dock that still does not load says so again.
import { DeferredLoadFailedToast } from "../DeferredLoadFailed.tsx";

export function ApprovalLoadFailed({ retry }: { readonly retry: () => void }) {
  return <DeferredLoadFailedToast retry={retry} onCancel={retry} />;
}
