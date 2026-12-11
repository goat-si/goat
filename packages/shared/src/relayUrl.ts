// Moved to @goat2/client (Cut 2C): apps/mobile imports it from there; v1 callers keep this path.
export * from "@goat2/client/relay-url";
import { normalizeSecureRelayUrl } from "@goat2/client/relay-url";

// Only v1 tests call this, so it stays with v1 instead of shipping in @goat2/client without a caller.
export function isSecureRelayUrl(value: string): boolean {
  return normalizeSecureRelayUrl(value) !== null;
}
