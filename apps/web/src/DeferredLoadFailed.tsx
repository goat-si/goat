// `failed` views for deferred surfaces (deferredSurface.ts) whose chunk did not load. Each says what happened and
// offers a retry, which fetches the chunk again and shows the surface once it arrives.
import { useEffect } from "react";
import { toastManager } from "./components/ui/toast";
import { webT } from "./i18n/index";

/**
 * For an on-demand dialog or overlay, which holds no place on screen: an error toast that closes with this view.
 * Try again fetches the chunk again; the toast closing any other way (dismissed, timed out) runs `onCancel`, which closes
 * the dialog's owner as its own Cancel would (so a request never stays pending and the next open fetches again).
 */
export function DeferredLoadFailedToast({ retry, onCancel }: { readonly retry: () => void; readonly onCancel?: (() => void) | undefined }) {
  // ratchet-allow react-effect-hooks -- one toast per failed load, closed when this view unmounts (retry or owner close).
  useEffect(() => {
    // Set once the toast closes for a retry or because this view went away: only a person's dismissal cancels.
    let settled = false;
    const id = toastManager.add({
      type: "error",
      title: webT("app.chunkLoadFailed"),
      actionProps: { children: webT("app.errorBoundary.tryAgain"), onClick: () => { settled = true; retry(); } },
      onClose: () => {
        if (settled) return;
        settled = true;
        onCancel?.();
      },
    });
    return () => {
      settled = true;
      toastManager.close(id);
    };
  }, []);
  return null;
}

/** For a surface that holds a place (a panel, a popup's body): the message and the retry in that place. */
export function DeferredLoadFailedNotice({ retry }: { readonly retry: () => void }) {
  return (
    <div
      data-deferred-load-failed=""
      role="alert"
      style={{ display: "flex", flexDirection: "column", alignItems: "center", gap: 12, padding: 24, textAlign: "center", color: "var(--fg-muted)", fontSize: 13 }}
    >
      <p style={{ margin: 0 }}>{webT("app.chunkLoadFailed")}</p>
      <button type="button" className="goat2-btn" onClick={retry}>{webT("app.errorBoundary.tryAgain")}</button>
    </div>
  );
}
