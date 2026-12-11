// `failed` views for deferred surfaces (deferredSurface.ts) whose chunk did not load. Each says what happened and
// offers a retry, which fetches the chunk again and shows the surface once it arrives.
import { useEffect } from "react";
import { toastManager } from "./components/ui/toast";
import { webT } from "./i18n/index";

/** For an on-demand dialog or overlay, which holds no place on screen: an error toast that closes with this view. */
export function DeferredLoadFailedToast({ retry }: { readonly retry: () => void }) {
  // ratchet-allow react-effect-hooks -- one toast per failed load, closed when this view unmounts (retry or owner close).
  useEffect(() => {
    const id = toastManager.add({
      type: "error",
      title: webT("app.chunkLoadFailed"),
      actionProps: { children: webT("app.errorBoundary.tryAgain"), onClick: retry },
    });
    return () => toastManager.close(id);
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
