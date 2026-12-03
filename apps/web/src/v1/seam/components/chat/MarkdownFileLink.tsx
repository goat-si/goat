// Seam (lane F, wp7 / Wave 2C + lane CM-5): replaces v1 apps/web/src/components/chat/MarkdownFileLink.tsx @916b5cc.
// Renders clickable workspace file links that open the file in GOAT 2's right-panel Files/Preview surface
// (or media lightbox / browser preview / editor when available), including native `.app` bundle icons.
// Drawn as v1 draws it (MarkdownFileLink.tsx:345-393 @ GOAT 1 HEAD): a ContextChip of kind "mention", whose "link"
// appearance reads as a link inside the sentence (the info color, the text's own font and baseline, a dashed underline
// on hover), with v1's .chat-markdown-file-link layout (index.css): an inline-block whose baseline is its label's and
// whose icon sits inline on that line. A flex or padded pill rode above the sentence and made its line taller.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { memo, type ReactNode } from "react";
import { ContextChip, ContextChipLabel } from "../../../components/ContextChip";
import { PierreEntryIcon } from "../../../components/chat/PierreEntryIcon";
import { buildNativeAppIconRef, NativeAppLogo } from "../../assets/NativeAppLogo.tsx";

const MARKDOWN_FILE_LINK_CLASS_NAME = "chat-markdown-file-link";

export const MarkdownFileLink = memo(function MarkdownFileLink(props: {
  readonly label: ReactNode;
  readonly href?: string | undefined;
  readonly targetPath?: string | undefined;
  readonly iconPath?: string | undefined;
  readonly panelPath?: string | null | undefined;
  readonly appIconPath?: string | undefined;
  readonly line?: number | undefined;
  readonly copyMarkdown?: string | undefined;
  readonly theme?: "light" | "dark" | undefined;
  readonly onOpenInPanel?: ((path: string) => void) | undefined;
  readonly onOpenMedia?: (() => void) | undefined;
  readonly onOpenInBrowser?: (() => void) | undefined;
  readonly onOpen?: (() => unknown) | undefined;
} & Record<string, unknown>) {
  const canOpenPanel = Boolean(props.panelPath && props.onOpenInPanel);
  const canActivate = Boolean(props.onOpenMedia || canOpenPanel || props.onOpenInBrowser || props.onOpen);
  const title = props.targetPath ?? props.href ?? (typeof props.label === "string" ? props.label : undefined);
  const iconPath =
    props.iconPath ?? props.appIconPath ?? props.targetPath ?? (typeof props.label === "string" ? props.label : "");
  // v1's FileTagChipContent (chat/FileTagChip.tsx:5-23): the entry's file-type icon, then the label.
  const fileIcon = (
    <PierreEntryIcon
      pathValue={iconPath}
      kind={iconPath.endsWith("/") ? "directory" : "file"}
      theme={props.theme === "dark" ? "dark" : "light"}
    />
  );
  const appRef =
    typeof props.appIconPath === "string" && props.appIconPath.trim().length > 0
      ? buildNativeAppIconRef({ bundlePath: props.appIconPath })
      : null;
  const content = (
    <>
      {appRef ? <NativeAppLogo app={appRef} className="size-[1em]" fallback={fileIcon} /> : fileIcon}
      <ContextChipLabel>{props.label}</ContextChipLabel>
    </>
  );

  if (!canActivate) {
    return (
      <ContextChip
        kind="mention"
        dir="ltr"
        className={MARKDOWN_FILE_LINK_CLASS_NAME}
        data-markdown-copy={props.copyMarkdown}
        title={title}
      >
        {content}
      </ContextChip>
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
    <ContextChip
      kind="mention"
      dir="ltr"
      render={<button type="button" />}
      className={MARKDOWN_FILE_LINK_CLASS_NAME}
      data-markdown-file-link={props.panelPath ?? props.targetPath ?? props.href ?? ""}
      data-markdown-copy={props.copyMarkdown}
      title={title}
      onClick={handleClick}
    >
      {content}
    </ContextChip>
  );
});
