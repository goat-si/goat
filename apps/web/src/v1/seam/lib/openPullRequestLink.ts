// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/lib/openPullRequestLink.ts @916b5cc. No pull request panel in GOAT 2: pull request links are ordinary links (the handlers report that they did not handle the click).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { MouseEvent } from "react";
import type { EnvironmentId, ScopedThreadRef } from "@goat/contracts";

export function useOpenChangeRequestLink(
  _threadRef?: ScopedThreadRef,
  _panelRef?: ScopedThreadRef,
): (
  event: Pick<MouseEvent<HTMLElement>, "preventDefault" | "stopPropagation" | "metaKey" | "ctrlKey">,
  targetUrl: string,
  targetThreadRef?: ScopedThreadRef,
  targetEnvironmentId?: EnvironmentId,
) => boolean {
  return () => false;
}

export function useOpenPrLink(_threadRef?: ScopedThreadRef) {
  return (_event: MouseEvent<HTMLElement>, _prUrl: string, _targetThreadRef?: ScopedThreadRef): boolean => false;
}
