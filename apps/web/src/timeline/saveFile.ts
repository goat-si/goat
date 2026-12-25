import { toastManager } from "~/components/ui/toast";
import { webT } from "~/timeline/webI18n";
import "~/i18n/groups/threadView.ts";

/** Longest wait for the person to answer the Save dialog. */
const SAVE_ANSWER_MS = 10 * 60_000;

/** Offers the saved copy's folder once the desktop app wrote it. A browser never says where it saved. */
function announceSaved(url: string, name: string) {
  const desktop = window.goat2Desktop;
  const reveal = desktop?.revealInFinder;
  if (!desktop?.onDownloadSaved || !reveal) return;
  const stop = desktop.onDownloadSaved((saved) => {
    if (saved.url !== url) return;
    done();
    toastManager.add({
      type: "success",
      title: webT("threadView.file.saved", { name }),
      actionProps: {
        children: webT("threadView.file.showInFolder"),
        onClick: () => {
          reveal(saved.path).catch(() => {
            toastManager.add({ type: "error", title: webT("threadView.file.folderFailed") });
          });
        },
      },
    });
  });
  const timer = setTimeout(stop, SAVE_ANSWER_MS);
  const done = () => {
    clearTimeout(timer);
    stop();
  };
}

/** Hands a file to the browser's download or the desktop app's Save dialog under its own name. */
export function saveFile(file: Blob, name: string) {
  // Blob downloads keep desktop's custom app scheme from navigating to an external browser.
  const url = URL.createObjectURL(file);
  // Scheduled before the click so the URL is revoked even if the click throws.
  setTimeout(() => URL.revokeObjectURL(url), 30_000);
  announceSaved(url, name);
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = name;
  anchor.click();
}
