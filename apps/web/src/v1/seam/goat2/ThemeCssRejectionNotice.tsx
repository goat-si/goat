// GOAT 1 ThemeCssRejectionNotice (apps/web/src/themeCssRejection.tsx, messages themeCssMessages.ts @916b5ccc1b2): the
// active theme's CSS was refused, so only its colors apply. Shown until a theme whose CSS applies (or one without CSS).
import { useSyncExternalStore } from "react";
import { useWebT } from "../../../i18n/index.ts";
import { getThemeCssRejection, subscribeThemeCssRejection } from "./themeCss.ts";

const notRejected = () => false as const;

export function ThemeCssRejectionNotice() {
  const t = useWebT();
  const rejected = useSyncExternalStore(subscribeThemeCssRejection, getThemeCssRejection, notRejected);
  if (!rejected) return null;
  return (
    <div
      role="alert"
      data-theme-css-rejection=""
      className="fixed right-4 top-4 z-[100] max-w-sm rounded-md border bg-background p-3 text-sm text-foreground shadow-lg"
    >
      {t(rejected === "resource" ? "settings.appearance.themeCss.resource" : "settings.appearance.themeCss.invalid")}
    </div>
  );
}
