// Seam (updated for P3-B built-in browser): replaces v1 apps/web/src/browser/openFileInPreview.ts @916b5cc.
// Opens web URLs in a right-panel Browser tab when GOAT 2's desktop preview bridge is active (Goat2BrowserHost); when
// unavailable (or for local file preview), returns v1's BrowserPreviewUnavailableError so callers fall back cleanly.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { ScopedThreadRef } from "@goat/contracts";
import * as Cause from "effect/Cause";
import * as Data from "effect/Data";
import { AsyncResult } from "effect/reactivity";
import type { AtomCommandResult } from "@goat/client-runtime/state/runtime";
import { isWebUrl } from "../../browser/webUrl";
import { randomUUID } from "../../lib/utils";
import { selectThreadRightPanelState, useRightPanelStore } from "../../rightPanelStore";
import { openGoat2BrowserTab } from "../previewStateStore";
import { isPreviewAvailableFor } from "./previewRuntime";

export const isBrowserPreviewFile = (path: string): boolean =>
  /\.(?:html?|pdf)$/i.test(path.split(/[?#]/, 1)[0] ?? "");

export class BrowserPreviewUnavailableError extends Data.TaggedError(
  "BrowserPreviewUnavailableError",
)<{
  readonly message: string;
}> {}

export class BrowserSettingsReadError extends Data.TaggedError("BrowserSettingsReadError")<{
  readonly cause: unknown;
}> {
  override get message(): string {
    return "Saved browser settings could not be loaded.";
  }
}

const unavailable = (message = "In-app browser is available in the GOAT desktop app."): Promise<AtomCommandResult<void, BrowserPreviewUnavailableError>> =>
  Promise.resolve(
    AsyncResult.failure<void, BrowserPreviewUnavailableError>(
      Cause.fail(new BrowserPreviewUnavailableError({ message })),
    ),
  );

// GOAT 2 has no local file preview in the browser tab yet (desktop app included), so this names that, not the app.
export async function openFileInPreview(_input: object) {
  return unavailable("File preview isn't available yet.");
}

export async function openUrlInPreview(input: {
  readonly threadRef?: ScopedThreadRef | null;
  readonly url?: string;
  readonly background?: boolean;
  readonly openPreview?: unknown;
  readonly profileId?: unknown;
}): Promise<AtomCommandResult<void, BrowserPreviewUnavailableError>> {
  const { threadRef, url, background } = input;
  if (!threadRef || !url || !isWebUrl(url) || !isPreviewAvailableFor(threadRef.environmentId)) {
    return unavailable();
  }
  const newTabId = randomUUID();
  openGoat2BrowserTab(threadRef, newTabId, url);
  const store = useRightPanelStore.getState();
  const before = selectThreadRightPanelState(store.byThreadKey, threadRef).activeSurfaceId;
  store.openBrowser(threadRef, newTabId);
  if (background && before !== null) {
    const after = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, threadRef);
    if (after.surfaces.some((surface) => surface.id === before)) store.activateSurface(threadRef, before);
  }
  return AsyncResult.success(undefined);
}
