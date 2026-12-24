// Seam for v1 apps/web/src/localApi.ts (goat 916b5ccc1b2): bridges system-browser links, folder picker,
// confirm dialog, context menu fallback, and external editor launch onto window.goat2Desktop.
import type { ConfirmDialogOptions, LaunchEditorInput } from "@goat2/contracts";
import { safeHttpUrl } from "./safeHttpUrl.ts";
import { showContextMenuFallback } from "./contextMenuFallback";
import { pickDesktopFolder, readGoat2DesktopBridge } from "./desktop/useDesktopBridges.ts";
import { confirmWithDialogFallback } from "./confirmDialog";
import { webT } from "./i18n/index.ts";

export type LocalOpenInEditorInput = LaunchEditorInput & {
  readonly line?: number;
  readonly col?: number;
};

export interface Goat2LocalApi {
  readonly dialogs: {
    readonly confirm: (message: string, options?: ConfirmDialogOptions) => Promise<boolean>;
    readonly pickFolder: (options?: { readonly initialPath?: string }) => Promise<string | null>;
  };
  readonly shell: {
    readonly openExternal: (url: string) => Promise<void>;
    readonly openInEditor: (input: LocalOpenInEditorInput) => Promise<void>;
  };
  readonly contextMenu: { readonly show: typeof showContextMenuFallback };
}

const api: Goat2LocalApi = {
  contextMenu: { show: showContextMenuFallback },
  dialogs: {
    confirm: (message, options) => confirmWithDialogFallback(message, options),
    pickFolder: (options) => pickDesktopFolder(options),
  },
  shell: {
    openExternal: async (url) => {
      const safeUrl = safeHttpUrl(url);
      if (!safeUrl) throw new Error(webT("appError.linkOpenFailed"));
      const bridge = readGoat2DesktopBridge();
      if (bridge?.openExternal) {
        let opened: boolean;
        try {
          opened = await bridge.openExternal(safeUrl);
        } catch {
          // Fall back to window.open if IPC bridge is unavailable.
          window.open(safeUrl, "_blank", "noopener,noreferrer");
          return;
        }
        if (opened) return;
        throw new Error(webT("appError.linkOpenFailed"));
      }
      window.open(safeUrl, "_blank", "noopener,noreferrer");
    },
    openInEditor: async (input) => {
      const bridge = readGoat2DesktopBridge();
      if (!bridge) {
        throw new Error(webT("appError.editorNeedsDesktop"));
      }
      if (input.editor === "file-manager" && input.reveal === true && bridge.revealInFinder) {
        await bridge.revealInFinder(input.cwd);
        return;
      }
      if (bridge.openInEditor) {
        await bridge.openInEditor({
          path: input.cwd,
          editor: input.editor,
          ...(input.line !== undefined ? { line: input.line } : {}),
          ...(input.col !== undefined ? { col: input.col } : {}),
          ...(input.projectRoot !== undefined ? { projectRoot: input.projectRoot } : {}),
          ...(input.reveal !== undefined ? { reveal: input.reveal } : {}),
        });
        return;
      }
      throw new Error(webT("appError.editorNeedsDesktop"));
    },
  },
};

export function ensureLocalApi(): Goat2LocalApi {
  return api;
}

/** wp7 (markdown links): GOAT 2 opens system-browser links with window.open (the Dev app hands them to the OS). */
export function readLocalApi(): Goat2LocalApi | undefined {
  return typeof window === "undefined" ? undefined : api;
}
