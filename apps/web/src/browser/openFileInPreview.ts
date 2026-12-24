// Seam (updated for P3-B built-in browser + U-25 isolated local file preview):
// replaces v1 apps/web/src/browser/openFileInPreview.ts @916b5cc.
// Opens web URLs and isolated local file previews (goat2-local-preview://) in a right-panel Browser tab
// when GOAT 2's desktop preview bridge is active (Goat2BrowserHost); when unavailable, returns v1's
// BrowserPreviewUnavailableError so callers fall back cleanly.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { ScopedThreadRef } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import * as Data from "effect/Data";
import { AsyncResult } from "effect/reactivity";
import type { AtomCommandResult } from "~/lib/atomCommands.ts";
import { isWebUrl } from "./webUrl";
import { randomUUID } from "../lib/utils";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore";
import { readGoat2PreviewBridge } from "../components/preview/previewBridge";
import { openGoat2BrowserTab } from "../previewStateStore";
import { isPreviewAvailableFor } from "./previewRuntime";
import "../i18n/groups/drawerView.ts";
import { webT } from "../i18n/index.ts";
import { canShowRightPanel } from "../rightPanel/panelHost";
import { openPanelTab } from "../rightPanel/openPanelTab";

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

export interface OpenFileInPreviewInput {
  readonly threadRef?: ScopedThreadRef | null | undefined;
  readonly filePath?: string | null | undefined;
  readonly workspaceRoot?: string | null | undefined;
  readonly background?: boolean | undefined;
  readonly httpBaseUrl?: unknown;
  readonly createAssetUrl?: unknown;
  readonly openPreview?: unknown;
  readonly profileId?: unknown;
}

const LOCAL_PREVIEW_PREFIX = "goat2-local-preview://";
const LOCAL_PREVIEW_TOKEN_PATTERN = /^[0-9a-f]{48}$/u;

const isValidLocalPreviewUrl = (rawUrl: string): boolean => {
  if (!rawUrl.startsWith(LOCAL_PREVIEW_PREFIX)) return false;
  try {
    const parsed = new URL(rawUrl);
    return (
      parsed.protocol === "goat2-local-preview:" &&
      LOCAL_PREVIEW_TOKEN_PATTERN.test(parsed.hostname) &&
      parsed.username === "" &&
      parsed.password === "" &&
      parsed.port === ""
    );
  } catch {
    return false;
  }
};

const unavailable = (
  message = webT("drawerView.browserDesktopOnly"),
): Promise<AtomCommandResult<void, BrowserPreviewUnavailableError>> =>
  Promise.resolve(
    AsyncResult.failure<void, BrowserPreviewUnavailableError>(
      Cause.fail(new BrowserPreviewUnavailableError({ message })),
    ),
  );

const openBrowserTabInPanel = (
  threadRef: ScopedThreadRef,
  url: string,
  background?: boolean,
): void => {
  const newTabId = randomUUID();
  openGoat2BrowserTab(threadRef, newTabId, url);
  const store = useRightPanelStore.getState();
  const before = selectThreadRightPanelState(store.byThreadKey, threadRef).activeSurfaceId;
  if (!background) {
    openPanelTab(threadRef, (panels) => panels.openBrowser(threadRef, newTabId));
    return;
  }
  store.openBrowser(threadRef, newTabId);
  if (before !== null) {
    const after = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, threadRef);
    if (after.surfaces.some((surface) => surface.id === before)) store.activateSurface(threadRef, before);
  }
};

export async function openFileInPreview(
  input: OpenFileInPreviewInput,
): Promise<AtomCommandResult<void, BrowserPreviewUnavailableError>> {
  const { threadRef, filePath, workspaceRoot, background } = input;
  const trimmedPath = typeof filePath === "string" ? filePath.trim() : "";
  if (!threadRef || trimmedPath.length === 0 || !isPreviewAvailableFor(threadRef.environmentId) || !canShowRightPanel(threadRef)) {
    return unavailable(webT("drawerView.localPreviewDesktopOnly"));
  }
  const bridge = readGoat2PreviewBridge();
  if (!bridge?.createLocalFilePreviewUrl) {
    return unavailable(webT("drawerView.localPreviewDesktopOnly"));
  }
  try {
    const trimmedWorkspace =
      typeof workspaceRoot === "string" && workspaceRoot.trim().length > 0 ? workspaceRoot : undefined;
    const result = await bridge.createLocalFilePreviewUrl({
      filePath: trimmedPath,
      ...(trimmedWorkspace !== undefined ? { workspaceRoot: trimmedWorkspace } : {}),
    });
    if (typeof result?.url !== "string" || !isValidLocalPreviewUrl(result.url)) {
      return unavailable(webT("drawerView.invalidLocalPreview"));
    }
    openBrowserTabInPanel(threadRef, result.url, background);
    return AsyncResult.success(undefined);
  } catch (error) {
    return unavailable(
      error instanceof Error && error.message.length > 0
        ? error.message
        : webT("drawerView.openLocalFailed"),
    );
  }
}

export async function openUrlInPreview(input: {
  readonly threadRef?: ScopedThreadRef | null;
  readonly url?: string;
  readonly background?: boolean;
  readonly openPreview?: unknown;
  readonly profileId?: unknown;
}): Promise<AtomCommandResult<void, BrowserPreviewUnavailableError>> {
  const { threadRef, url, background } = input;
  if (!threadRef || !url || !isWebUrl(url) || !isPreviewAvailableFor(threadRef.environmentId) || !canShowRightPanel(threadRef)) {
    return unavailable();
  }
  openBrowserTabInPanel(threadRef, url, background);
  return AsyncResult.success(undefined);
}
