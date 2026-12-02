// Seam (lane F, wp7 / Wave 2C + lane CM-5): replaces v1 apps/web/src/components/chat/MarkdownFileLink.tsx @916b5cc.
// Renders clickable workspace file links that open the file in GOAT 2's right-panel Files/Preview surface
// (or media lightbox / browser preview / editor when available), including native `.app` bundle icons.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { memo, type ReactNode } from "react";
import { buildNativeAppIconRef, NativeAppLogo } from "../../assets/NativeAppLogo.tsx";

export const MarkdownFileLink = memo(function MarkdownFileLink(props: {
  readonly label: ReactNode;
  readonly href?: string | undefined;
  readonly targetPath?: string | undefined;
  readonly panelPath?: string | null | undefined;
  readonly appIconPath?: string | undefined;
  readonly line?: number | undefined;
  readonly copyMarkdown?: string | undefined;
  readonly onOpenInPanel?: ((path: string) => void) | undefined;
  readonly onOpenMedia?: (() => void) | undefined;
  readonly onOpenInBrowser?: (() => void) | undefined;
  readonly onOpen?: (() => unknown) | undefined;
} & Record<string, unknown>) {
  const canOpenPanel = Boolean(props.panelPath && props.onOpenInPanel);
  const canActivate = Boolean(props.onOpenMedia || canOpenPanel || props.onOpenInBrowser || props.onOpen);
  const title = props.targetPath ?? props.href ?? (typeof props.label === "string" ? props.label : undefined);
  const appRef =
    typeof props.appIconPath === "string" && props.appIconPath.trim().length > 0
      ? buildNativeAppIconRef({ bundlePath: props.appIconPath })
      : null;
  const appIcon = appRef ? <NativeAppLogo app={appRef} className="size-3.5" fallback={null} /> : null;

  if (!canActivate) {
    return (
      <code
        data-markdown-copy={props.copyMarkdown}
        title={title}
        className={appIcon ? "inline-flex items-center gap-1 align-baseline" : undefined}
      >
        {appIcon}
        {props.label}
      </code>
    );
  }

  const handleClick = () => {
    if (props.onOpenMedia) {
      props.onOpenMedia();
      return;
    }
    if (props.panelPath && props.onOpenInPanel) {
      props.onOpenInPanel(props.panelPath);
      return;
    }
    if (props.onOpenInBrowser) {
      props.onOpenInBrowser();
      return;
    }
    if (props.onOpen) {
      void props.onOpen();
    }
  };

  return (
    <button
      type="button"
      data-markdown-file-link={props.panelPath ?? props.targetPath ?? props.href ?? ""}
      data-markdown-copy={props.copyMarkdown}
      title={title}
      onClick={handleClick}
      className="inline-flex max-w-full items-center gap-1 rounded bg-muted/70 px-1.5 py-0.5 font-mono text-[0.85em] text-foreground underline decoration-border underline-offset-2 transition-colors hover:bg-muted hover:decoration-foreground/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring align-baseline"
    >
      {appIcon}
      <span className="truncate">{props.label}</span>
    </button>
  );
});
