// GOAT 1 ThemeCssRejectionNotice (apps/web/src/themeCssRejection.tsx, messages themeCssMessages.ts @916b5ccc1b2): the
// active theme's CSS was refused, so only its colors apply. Shown until a theme whose CSS applies (or one without CSS), or
// until a person closes it (PR-038: the close button, or Escape while it has focus); it stays closed for that stylesheet.
import { useRef, useSyncExternalStore } from "react";
import { XIcon } from "./components/solar";
import { useEscapeLayer } from "./cua/useEscapeLayer.ts";
import { useWebT } from "./i18n/index.ts";
import { dismissThemeCssRejection, getThemeCssRejectionNotice, subscribeThemeCssRejection } from "./themeCss.ts";
import { escapeOwnedAbove } from "./ui-state/escapeStack.ts";

const notRejected = () => false as const;

export function ThemeCssRejectionNotice() {
  const t = useWebT();
  const rejected = useSyncExternalStore(subscribeThemeCssRejection, getThemeCssRejectionNotice, notRejected);
  const noticeRef = useRef<HTMLDivElement | null>(null);
  // Escape answers only from inside the notice (it never takes focus on its own), below dialogs and menus.
  useEscapeLayer({
    tier: "overlayPanel",
    enabled: rejected !== false,
    claims: (event) =>
      !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey &&
      event.target instanceof Node && noticeRef.current?.contains(event.target) === true && !escapeOwnedAbove(event.target),
    onEscape: dismissThemeCssRejection,
  });
  if (!rejected) return null;
  return (
    <div
      ref={noticeRef}
      role="alert"
      data-theme-css-rejection=""
      className="fixed right-4 top-4 z-[100] flex max-w-sm items-start gap-2 rounded-md border bg-background p-3 text-sm text-foreground shadow-lg"
    >
      <p className="m-0 min-w-0 flex-1">
        {t(rejected === "resource" ? "settings.appearance.themeCss.resource" : "settings.appearance.themeCss.invalid")}
      </p>
      <button
        type="button"
        data-theme-css-rejection-dismiss=""
        aria-label={t("settings.appearance.themeCss.dismiss")}
        onClick={dismissThemeCssRejection}
        className="-m-1 inline-flex size-6 shrink-0 items-center justify-center rounded text-muted-foreground hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
      >
        <XIcon className="size-3.5" aria-hidden="true" />
      </button>
    </div>
  );
}
