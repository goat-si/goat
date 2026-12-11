// Seam (ported from GOAT v1 apps/web/src/browser/browserLinkTarget.ts @916b5ccc1b2, MIT): resolves whether a web link
// opens in GOAT 2's built-in desktop Browser tab or the system browser based on user preference, modifier keys, URL
// safety, and live preview availability (window.goat2Desktop.preview).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { BrowserLinkTarget, EnvironmentId } from "@goat2/contracts";
import { isWebUrl } from "../../browser/webUrl";
import { ensureClientSettingsHydrated, getClientSettings } from "../hooks/useSettings";
import { isPreviewAvailableFor } from "./previewRuntime";

export { isWebUrl };

export interface ResolveLinkTargetInput {
  readonly url: string;
  readonly event: { readonly metaKey: boolean; readonly ctrlKey: boolean; readonly button?: number | undefined };
  readonly preference: BrowserLinkTarget;
  readonly canOpenInApp: boolean;
}

export function resolveLinkTarget(input: ResolveLinkTargetInput): BrowserLinkTarget {
  if (input.event.metaKey || input.event.ctrlKey || input.event.button === 1) return "system";
  if (input.preference !== "app") return "system";
  if (!input.canOpenInApp) return "system";
  if (!isWebUrl(input.url)) return "system";
  return "app";
}

export async function resolveBrowserLinkTargetPreference(): Promise<BrowserLinkTarget> {
  await ensureClientSettingsHydrated();
  return getClientSettings().browserLinkTarget;
}

export function canOpenLinksInApp(threadRef: { readonly environmentId: string } | null | undefined): boolean {
  return threadRef != null && isPreviewAvailableFor(threadRef.environmentId as EnvironmentId);
}
