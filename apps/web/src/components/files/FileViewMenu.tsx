import { EllipsisIcon, CopyIcon, CheckIcon, ExternalLinkIcon } from "~/components/solar";
import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentId, ProjectReadFileResult, ScopedThreadRef } from "@goat2/contracts";
import {
  resolveEditorCommandFromKeyboardEvent,
  resolveFindAgainShortcut,
} from "@pierre/diffs/edit";
import { type ReactNode, useEffect, useRef, useState } from "react";

import { Popover, PopoverPopup, PopoverTrigger } from "~/components/ui/popover";
import { Button } from "~/components/ui/button";
import { Menu, MenuItem, MenuPopup, MenuShortcut, MenuTrigger } from "~/components/ui/menu";
import { toastManager } from "~/components/ui/toast";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/tooltip";
import { useFileContextMenu } from "~/fileContextMenu";
import { copyFilePath, resolveFilePathCopyTargets } from "~/filePathCopy";
import { useStableCallback } from "~/hooks/useStableCallback";
import { useCopyToClipboard } from "~/hooks/useCopyToClipboard";
import { isTextFieldFocused } from "~/lib/editableFocus";
import { isMacPlatform } from "~/lib/utils";
import { useRightPanelStore } from "~/rightPanelStore";
import { primaryServerKeybindingsAtom } from "~/state/server";

import { useWebT } from "../../i18n/index.ts";
import {
  isValidSurfaceTargetPath,
  popOutSurface,
  useIsInSurfacePopout,
} from "../../popout/surfacePopout.ts";
import { copyFileContents, copyFileNames } from "./fileContentsCopy";
import { sourceEditorContent } from "./sourceEditorContent";
import { FileGoToLine } from "./FileGoToLine";
import { FileSurfaceAction } from "./fileSurfaceChrome";
import { copyFilePathsForCommand } from "./filePathCopyShortcut";
import { FileShortcutsHelp } from "./FileShortcutsHelp";
import { FILE_TREE_FOCUS_REQUEST } from "./fileTreeShortcuts";
import {
  FILE_ITEM_COMMANDS,
  fileViewCommandForEvent,
  fileViewShortcutLabel,
  type FileViewCommand,
} from "./fileViewCommands";
import "../../i18n/groups/fileView.ts";

const VIEW_COMMANDS: readonly FileViewCommand[] = [
  ...FILE_ITEM_COMMANDS,
  "files.find",
  "files.goToLine",
];

export function editorFindOpen(content: HTMLElement): boolean {
  const root = content.getRootNode();
  return (
    root instanceof ShadowRoot &&
    root.querySelector("[data-search-panel]")?.shadowRoot?.querySelector("input[data-search]") !=
      null
  );
}

/**
 * Pierre handles find-next on its text only, and only while its find bar is open
 * (Cmd+G on macOS, Ctrl+G elsewhere). There that key stays find-next.
 */
export function keepsEditorFindAgain(
  event: KeyboardEvent,
  where: { readonly inEditor: boolean; readonly findOpen: boolean; readonly isMac: boolean },
): boolean {
  return (
    where.inEditor && where.findOpen && resolveFindAgainShortcut(event, where.isMac) !== undefined
  );
}

/**
 * The open file's header actions and its keyboard shortcuts. Shortcuts act while focus
 * is anywhere in its view ([data-file-view]); the Files panel inside the view handles
 * its own rows in its own capture listener.
 */
export function FileViewMenu(props: {
  children?: ReactNode;
  filePath: string;
  workspaceRoot: string;
  environmentId: EnvironmentId;
  threadRef: ScopedThreadRef;
  /** The file's read, or null for a folder or media. */
  readResult: ProjectReadFileResult | null;
  onRefresh?: (() => void) | undefined;
}) {
  const t = useWebT();
  const inSurfacePopout = useIsInSurfacePopout();
  const canPopOutFile = !inSurfacePopout && isValidSurfaceTargetPath(props.filePath);
  const { relativePath, fullPath } = resolveFilePathCopyTargets(props);
  const keybindings = useAtomValue(primaryServerKeybindingsAtom);
  const fileContextMenu = useFileContextMenu(props.environmentId);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const [goToLineOpen, setGoToLineOpen] = useState(false);
  const copyableContents =
    props.readResult && !props.readResult.truncated ? props.readResult.contents : "";
  const { copyToClipboard, isCopied } = useCopyToClipboard({
    target: props.filePath,
    onError: (error) =>
      toastManager.add({ type: "error", title: t("files.preview.copyFailedTitle"), description: error.message }),
  });
  const view = () => triggerRef.current?.closest<HTMLElement>("[data-file-view]") ?? null;
  const focusView = () => {
    const element = view();
    if (element) (sourceEditorContent(element) ?? element).focus();
  };
  const copyContents = () =>
    props.readResult === null
      ? toastManager.add({ type: "error", title: t("fileView.copy.openTextFile") })
      : copyFileContents(props.filePath, { _tag: "Success", value: props.readResult });
  const reveal = () =>
    fileContextMenu.capabilities.revealLabel === undefined
      ? toastManager.add({ type: "error", title: t("fileView.copy.revealUnavailable") })
      : fileContextMenu.activate("reveal-in-folder", {
          environmentId: props.environmentId,
          filePath: props.filePath,
          workspaceRoot: props.workspaceRoot,
        });
  // Capture runs before Pierre's editor handles its own keys, so a file command bound to
  // one of them still runs; the editor's find and find-next keep theirs (below).
  const handleShortcut = useStableCallback((event: KeyboardEvent) => {
    if (event.isComposing || isTextFieldFocused(event.target)) return;
    const path = event.composedPath();
    const fromTree = path.some(
      (node) => node instanceof Element && node.hasAttribute("data-file-browser-panel"),
    );
    if (fromTree) return;
    const command = fileViewCommandForEvent(event, keybindings, VIEW_COMMANDS);
    if (command === null) return;
    const element = view();
    const content = element === null ? null : sourceEditorContent(element);
    const inEditor = content !== null && path.includes(content);
    const mac = isMacPlatform(navigator.platform);
    if (command === "files.goToLine") {
      if (props.readResult === null) return;
      const findOpen = content !== null && editorFindOpen(content);
      if (keepsEditorFindAgain(event, { inEditor, findOpen, isMac: mac })) return;
    }
    if (command === "files.find") {
      // Read-only and rendered views have no in-app find; thread or browser find keeps the key.
      if (content === null) return;
      if (
        inEditor &&
        resolveEditorCommandFromKeyboardEvent(event, undefined, mac) === "openSearchPanel"
      ) {
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      content.focus();
      // The editor has no API to open its find, so send it its own key. A non-composed
      // event stays inside the editor's shadow root: no window listener sees it.
      content.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "f",
          code: "KeyF",
          metaKey: mac,
          ctrlKey: !mac,
          bubbles: true,
          cancelable: true,
          composed: false,
        }),
      );
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    if (event.repeat) return;
    if (command === "files.copyPath" || command === "files.copyRelativePath") {
      void copyFilePathsForCommand(command, [props.filePath], props.workspaceRoot);
    } else if (command === "files.copyName") {
      void copyFileNames([props.filePath]);
    } else if (command === "files.copyContents") {
      void copyContents();
    } else if (command === "files.revealInFileManager") {
      void reveal();
    } else if (command === "files.refresh") {
      props.onRefresh?.();
    } else if (command === "files.toggleFocus") {
      element
        ?.querySelector("[data-file-browser-panel]")
        ?.dispatchEvent(new CustomEvent(FILE_TREE_FOCUS_REQUEST));
    } else if (command === "files.goToLine") {
      setGoToLineOpen(true);
    }
  });
  useEffect(() => {
    const element = triggerRef.current?.closest<HTMLElement>("[data-file-view]");
    if (!element) return;
    element.addEventListener("keydown", handleShortcut, true);
    return () => element.removeEventListener("keydown", handleShortcut, true);
  }, [handleShortcut]);
  const label = (command: FileViewCommand) => fileViewShortcutLabel(keybindings, command);
  const item = (command: FileViewCommand, text: string, run: () => void) => {
    const shortcut = label(command);
    return (
      <MenuItem onClick={run}>
        {text}
        {shortcut ? <MenuShortcut>{shortcut}</MenuShortcut> : null}
      </MenuItem>
    );
  };
  return (
    <>
      {goToLineOpen && props.readResult !== null ? (
        <FileGoToLine
          contents={props.readResult.contents}
          shortcut={label("files.goToLine")}
          onSubmit={(line) => {
            setGoToLineOpen(false);
            useRightPanelStore.getState().openFile(props.threadRef, props.filePath, line);
            focusView();
          }}
          onClose={() => {
            setGoToLineOpen(false);
            focusView();
          }}
        />
      ) : null}
      <Menu>
        <Tooltip>
          <TooltipTrigger
            render={
              <MenuTrigger
                ref={triggerRef}
                render={<Button variant="ghost-muted" size="icon-sm" aria-label={t("fileView.copy.filePath")} />}
              />
            }
          >
            <CopyIcon className="size-3.5" />
          </TooltipTrigger>
          <TooltipPopup>
            <div>{t("mediaGen.card.copyPath")}</div>
            <div className="text-muted-foreground">
              {t("fileView.copy.relativeFrom", { root: props.workspaceRoot })}
            </div>
          </TooltipPopup>
        </Tooltip>
        <MenuPopup align="end">
          {relativePath !== null
            ? item(
                "files.copyRelativePath",
                t("chat.copyRelativePath"),
                () => void copyFilePath(relativePath, "Relative path"),
              )
            : null}
          {fullPath !== null
            ? item(
                "files.copyPath",
                t("chat.copyFullPath"),
                () => void copyFilePath(fullPath, "Full path"),
              )
            : null}
          {item("files.copyName", t("fileView.copy.nameOne"), () => void copyFileNames([props.filePath]))}
          {props.readResult !== null
            ? item("files.copyContents", t("files.preview.copyContents"), () => void copyContents())
            : null}
        </MenuPopup>
      </Menu>
      <Popover>
        <Tooltip>
          <TooltipTrigger render={
            <PopoverTrigger render={<Button variant="ghost-muted" size="icon-xs" aria-label={t("sidebar.menu.more")} />} />
          }>
            <EllipsisIcon className="size-3.5" />
          </TooltipTrigger>
          <TooltipPopup>{t("sidebar.menu.more")}</TooltipPopup>
        </Tooltip>
        <PopoverPopup align="end" padding="compact" keepMounted>
          <div className="flex items-center gap-1">
            <FileShortcutsHelp />
            {copyableContents ? (
              <FileSurfaceAction
                label={isCopied ? t("files.preview.copied") : t("files.preview.copyContents")}
                onPress={() => copyToClipboard(copyableContents, undefined)}
              >
                {isCopied ? <CheckIcon className="size-3.5" /> : <CopyIcon className="size-3.5" />}
              </FileSurfaceAction>
            ) : null}
            {canPopOutFile ? (
              <FileSurfaceAction
                label={t("popout.surface.openFile")}
                onPress={() =>
                  void popOutSurface({
                    surface: "file",
                    environmentId: props.environmentId,
                    threadKey: props.threadRef.threadId,
                    targetPath: props.filePath,
                  })
                }
              >
                <ExternalLinkIcon className="size-3.5" />
              </FileSurfaceAction>
            ) : null}
            {props.children}
          </div>
        </PopoverPopup>
      </Popover>
    </>
  );
}
