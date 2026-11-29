// v1 PreviewView.tsx handleCapture (apps/web/src/components/preview/PreviewView.tsx:473-709 @916b5ccc1b2) lifted as a
// function for the GOAT 2 Browser tab (P3-B slice 2b): click = screenshot with v1's toast (Copy image / Copy path /
// Reveal), Shift-click = start recording, click while recording = stop with v1's "Recording saved" toast (Reveal /
// Copy path), and v1's error toasts. The body below the guard is v1's, unchanged; what v1 read from the component
// (previewBridge, runtimeTabId, tabId, threadRef, recordingRuntimeTabId; :158-167) comes in as `target`.
import type { ScopedThreadRef } from "@goat/contracts";

import {
  isBrowserRecordingStartCancelledError,
  startBrowserRecording,
  stopBrowserRecording,
} from "../../../browser/browserRecording";
import { revealInFileExplorerLabel } from "../../../components/preview/fileExplorerLabel";
import type { PreviewBridge } from "../../../components/preview/previewBridge";
import { stackedThreadToast, toastManager } from "../../../components/ui/toast";

/** What v1's handleCapture read from PreviewView. */
export interface PreviewCaptureTarget {
  readonly bridge: Pick<PreviewBridge, "captureScreenshot" | "revealArtifact" | "copyArtifactToClipboard"> | null;
  readonly runtimeTabId: string | null;
  readonly tabId: string | null;
  readonly threadRef: ScopedThreadRef;
  /** The tab's running recording, if any (v1 recordingRuntimeTabId). */
  readonly recordingRuntimeTabId: string | null;
}

export function handlePreviewCapture(target: PreviewCaptureTarget, record: boolean): void {
  const { runtimeTabId, tabId, threadRef, recordingRuntimeTabId } = target;
  if (!target.bridge || !runtimeTabId || !tabId) return;
  const bridge = target.bridge;
  if (recordingRuntimeTabId) {
    void stopBrowserRecording(recordingRuntimeTabId).then(
      (artifact) => {
        if (!artifact) return;
        let pathCopied = false;
        let toastId: ReturnType<typeof toastManager.add>;

        const copyPath = () => {
          if (!navigator.clipboard?.writeText) {
            toastManager.update(
              toastId,
              stackedThreadToast({
                type: "error",
                title: "Unable to copy recording path",
                description: "Clipboard API unavailable.",
                actionProps: revealAction,
              }),
            );
            return;
          }

          void navigator.clipboard.writeText(artifact.path).then(
            () => {
              pathCopied = true;
              updateRecordingToast();
              window.setTimeout(() => {
                pathCopied = false;
                updateRecordingToast();
              }, 2_000);
            },
            (error) => {
              toastManager.update(
                toastId,
                stackedThreadToast({
                  type: "error",
                  title: "Unable to copy recording path",
                  description: error instanceof Error ? error.message : "An error occurred.",
                  actionProps: revealAction,
                }),
              );
            },
          );
        };

        const revealAction = {
          children: revealInFileExplorerLabel(navigator.platform),
          onClick: () => void bridge.revealArtifact(artifact.path),
        };
        const updateRecordingToast = () => {
          toastManager.update(
            toastId,
            stackedThreadToast({
              type: "success",
              title: "Recording saved",
              actionProps: revealAction,
              data: {
                secondaryActionProps: {
                  children: pathCopied ? "Copied!" : "Copy path",
                  disabled: pathCopied,
                  onClick: copyPath,
                },
                secondaryActionVariant: "outline",
              },
            }),
          );
        };

        toastId = toastManager.add(
          stackedThreadToast({
            type: "success",
            title: "Recording saved",
            actionProps: revealAction,
            data: {
              secondaryActionProps: {
                children: "Copy path",
                onClick: copyPath,
              },
              secondaryActionVariant: "outline",
            },
          }),
        );
      },
      (error) => {
        toastManager.add({
          type: "error",
          title: "Unable to stop recording",
          description: error instanceof Error ? error.message : "An error occurred.",
        });
      },
    );
    return;
  }
  if (record) {
    void startBrowserRecording(runtimeTabId, threadRef, tabId).catch((error) => {
      const description = error instanceof Error ? error.message : "An error occurred.";
      if (isBrowserRecordingStartCancelledError(error)) return;
      toastManager.add({
        type: "error",
        title: "Unable to start recording",
        description,
      });
    });
    return;
  }
  void bridge.captureScreenshot(runtimeTabId).then(
    (artifact) => {
      const revealAction = {
        children: revealInFileExplorerLabel(navigator.platform),
        onClick: () => void bridge.revealArtifact(artifact.path),
      };
      let pathCopied = false;
      let imageCopied = false;
      let toastId: ReturnType<typeof toastManager.add>;

      const updateScreenshotToast = (
        type: "success" | "error" = "success",
        title = "Screenshot saved",
        description?: string,
      ) => {
        toastManager.update(
          toastId,
          stackedThreadToast({
            type,
            title,
            description,
            actionProps: {
              children: imageCopied ? "Copied!" : "Copy image",
              disabled: imageCopied,
              onClick: copyImage,
            },
            data: {
              additionalActions: [
                {
                  id: "copy-path",
                  props: {
                    children: pathCopied ? "Copied!" : "Copy path",
                    disabled: pathCopied,
                    onClick: copyPath,
                  },
                },
              ],
              secondaryActionProps: {
                ...revealAction,
              },
              secondaryActionVariant: "outline",
            },
          }),
        );
      };

      const copyPath = () => {
        if (!navigator.clipboard?.writeText) {
          updateScreenshotToast(
            "error",
            "Unable to copy screenshot path",
            "Clipboard API unavailable.",
          );
          return;
        }

        void navigator.clipboard.writeText(artifact.path).then(
          () => {
            pathCopied = true;
            updateScreenshotToast();
            window.setTimeout(() => {
              pathCopied = false;
              updateScreenshotToast();
            }, 2_000);
          },
          (error) => {
            updateScreenshotToast(
              "error",
              "Unable to copy screenshot path",
              error instanceof Error ? error.message : "An error occurred.",
            );
          },
        );
      };

      const copyImage = () => {
        void bridge.copyArtifactToClipboard(artifact.path).then(
          () => {
            imageCopied = true;
            updateScreenshotToast();
            window.setTimeout(() => {
              imageCopied = false;
              updateScreenshotToast();
            }, 2_000);
          },
          (error) => {
            updateScreenshotToast(
              "error",
              "Unable to copy screenshot",
              error instanceof Error ? error.message : "An error occurred.",
            );
          },
        );
      };

      toastId = toastManager.add(
        stackedThreadToast({
          type: "success",
          title: "Screenshot saved",
          actionProps: {
            children: "Copy image",
            onClick: copyImage,
          },
          data: {
            additionalActions: [
              {
                id: "copy-path",
                props: {
                  children: "Copy path",
                  onClick: copyPath,
                },
              },
            ],
            secondaryActionProps: {
              ...revealAction,
            },
            secondaryActionVariant: "outline",
          },
        }),
      );
    },
    (error) => {
      toastManager.add({
        type: "error",
        title: "Unable to capture screenshot",
        description: error instanceof Error ? error.message : "An error occurred.",
      });
    },
  );
}
