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
