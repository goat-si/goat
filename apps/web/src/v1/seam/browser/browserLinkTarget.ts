// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/browser/browserLinkTarget.ts @916b5cc. GOAT 2 has no in-app browser, so every link opens in the system browser (what v1 resolves when canOpenInApp is false).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { BrowserLinkTarget } from "@goat/contracts";

export interface ResolveLinkTargetInput {
  readonly url: string;
  readonly event: { readonly metaKey: boolean; readonly ctrlKey: boolean; readonly button?: number | undefined };
  readonly preference: BrowserLinkTarget;
  readonly canOpenInApp: boolean;
}

export function resolveLinkTarget(_input: ResolveLinkTargetInput): BrowserLinkTarget {
  return "system";
}

/** v1 browserLinkTarget.ts:34-36 (P3-R 2b, V2ItemInspector): links open in the app only where a preview browser exists; GOAT 2 has none yet (P3-B). */
export function canOpenLinksInApp(_threadRef: { readonly environmentId: string } | null | undefined): boolean {
  return false;
}
