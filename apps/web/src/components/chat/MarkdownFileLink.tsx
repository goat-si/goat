// Seam (lane F, wp7 / Wave 2C + lane CM-5): replaces v1 apps/web/src/components/chat/MarkdownFileLink.tsx @916b5cc.
// Renders clickable workspace file links that open the file in GOAT 2's right-panel Files/Preview surface
// (or media lightbox / browser preview / editor when available), including native `.app` bundle icons.
// Drawn as v1 draws it (MarkdownFileLink.tsx:345-393 @ GOAT 1 HEAD): a ContextChip of kind "mention", whose "link"
// appearance reads as a link inside the sentence (the info color, the text's own font and baseline, a dashed underline
// on hover), with v1's .chat-markdown-file-link layout (index.css): an inline-block whose baseline is its label's and
// whose icon sits inline on that line. A flex or padded pill rode above the sentence and made its line taller.
// v1's file actions come back on the chip (MarkdownFileLink.tsx @ GOAT 1 HEAD): Cmd/Ctrl+click reveals the file in the
// file manager, and a right click offers Open in sidebar, Reveal, Open in the editor or default app, and Copy path. The
// caller passes only the actions this machine can run (no reveal or open for a thread on another machine).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { memo, type MouseEvent as ReactMouseEvent, type ReactNode } from "react";
import { ContextChip, ContextChipLabel } from "../ContextChip";
import { ContextMenu, ContextMenuTrigger, MenuItem, MenuPopup } from "../ui/menu";
import { PierreEntryIcon } from "./PierreEntryIcon";
import { buildNativeAppIconRef, NativeAppLogo } from "../../assets/NativeAppLogo.tsx";
import { copyFilePath } from "../../filePathCopy";
import { webT } from "../../i18n/index.ts";

const MARKDOWN_FILE_LINK_CLASS_NAME = "chat-markdown-file-link";

export interface MarkdownFileLinkCopyPaths {
  readonly fullPath: string;
  readonly relativePath: string;
}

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
  /** Reveal in Finder / Explorer / Files; absent where this machine cannot reveal the file. */
  readonly onReveal?: (() => unknown) | undefined;
  readonly revealLabel?: string | undefined;
  readonly openInEditorMenuLabel?: string | undefined;
  readonly resolveCopyPaths?: (() => Promise<MarkdownFileLinkCopyPaths>) | undefined;
} & Record<string, unknown>) {
  const canOpenPanel = Boolean(props.panelPath && props.onOpenInPanel);
  const canActivate = Boolean(props.onOpenMedia || canOpenPanel || props.onOpenInBrowser || props.onOpen);
  const canReveal = props.onReveal !== undefined && props.revealLabel !== undefined;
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

  const handleClick = (event: ReactMouseEvent) => {
    if ((event.metaKey || event.ctrlKey) && canReveal) {
      event.preventDefault();
      void props.onReveal?.();
      return;
    }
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

  const chip = (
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
  const { panelPath, onOpenInPanel, onReveal, revealLabel, resolveCopyPaths } = props;
  const menuItems = [
    panelPath && onOpenInPanel
      ? { id: "open-in-sidebar", label: webT("chat.openInSidebar"), run: () => onOpenInPanel(panelPath) }
      : null,
    onReveal && revealLabel !== undefined ? { id: "reveal", label: revealLabel, run: () => onReveal() } : null,
    props.onOpen
      ? { id: "open", label: props.openInEditorMenuLabel ?? webT("chat.openFile"), run: () => props.onOpen?.() }
      : null,
    resolveCopyPaths
      ? {
          id: "copy-full",
          label: webT("chat.copyFullPath"),
          run: async () => {
            const paths = await resolveCopyPaths();
            await copyFilePath(paths.fullPath, "Full path");
          },
        }
      : null,
  ].filter((item) => item !== null);
  if (menuItems.length === 0) return chip;
  // display: contents keeps the chip itself on the sentence's line; the trigger only listens for the right click.
  return (
    <ContextMenu>
      <ContextMenuTrigger render={<span style={{ display: "contents" }} />} data-markdown-file-menu="">
        {chip}
      </ContextMenuTrigger>
      <MenuPopup width="content" data-markdown-file-menu-popup="">
        {menuItems.map((item) => (
          <MenuItem key={item.id} data-markdown-file-action={item.id} onClick={() => void item.run()}>
            {item.label}
          </MenuItem>
        ))}
      </MenuPopup>
    </ContextMenu>
  );
});
