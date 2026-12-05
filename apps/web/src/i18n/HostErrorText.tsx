import { useWebLocale } from "./index";
import { localizeHostError } from "./hostErrors";

/** Translate client-generated host errors at render time; keep unknown server text unchanged. */
export function HostErrorText({ message }: { readonly message: string }) {
  const locale = useWebLocale();
  return <>{localizeHostError(message, locale)}</>;
}
