// Seam (P3-B slice 1): replaces v1 apps/web/src/browser/browserRecording.ts @916b5ccc1b2 (855 lines).
// v1 records a browser tab (desktop screencast frames composited into a MediaRecorder) and indexes the tabs being
// recorded. Recording comes in slice 2 with the capture UI and packages/secret-redaction (plan Revision A1 P1-3); this
// slice offers no way to start one (PreviewChromeRow gets no onCapture), so no tab is ever recording. The two names the
// lifted files read answer from that fact with v1's own results for a tab that is not recording:
// useActiveBrowserRecordingTabIds -> the empty index (v1 :158-165 initial value), stopBrowserRecording -> null
// (v1 :820-825, no active recording for the tab). docs/PROVENANCE.md bridge table.
import type { DesktopPreviewRecordingArtifact } from "@goat/contracts";

const NO_RECORDING_TAB_IDS: ReadonlySet<string> = new Set<string>();

export function useActiveBrowserRecordingTabIds(): ReadonlySet<string> {
  return NO_RECORDING_TAB_IDS;
}

export function stopBrowserRecording(_tabId: string): Promise<DesktopPreviewRecordingArtifact | null> {
  return Promise.resolve(null);
}
