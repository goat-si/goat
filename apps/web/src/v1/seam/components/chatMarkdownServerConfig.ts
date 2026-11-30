// Seam (lane F, wp7 / Wave 3-3): replaces v1 apps/web/src/components/chatMarkdownServerConfig.ts @916b5cc.
// Exposes live desktop editor availability, platform (`isMacOS`), and file-manager reveal label from window.goat2Desktop.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EditorId, EnvironmentId, ExecutionEnvironmentPlatformOs } from "@goat/contracts";
import { Atom } from "effect/reactivity";
import {
  revealInFileExplorerLabelForKind,
  revealInFileExplorerLabelForOs,
} from "../../components/preview/fileExplorerLabel";
import {
  loadDesktopAvailableEditors,
  readDesktopAvailableEditorsSnapshot,
  type DesktopAvailableEditorsSnapshot,
} from "../state/shell";

export interface MarkdownServerConfigFields {
  readonly isMacOS: boolean;
  readonly pullRequestsEnabled: boolean;
  readonly availableEditors: ReadonlyArray<EditorId>;
  readonly revealInFileManagerLabel: string | undefined;
}

const NO_MARKDOWN_EDITORS: ReadonlyArray<EditorId> = [];

function detectPlatformOs(): ExecutionEnvironmentPlatformOs {
  if (typeof window !== "undefined") {
    const desktopPlatform = (window as { goat2Desktop?: { readonly platform?: string } }).goat2Desktop?.platform;
    if (desktopPlatform === "darwin") return "darwin";
    if (desktopPlatform === "win32") return "windows";
    if (desktopPlatform === "linux") return "linux";
  }
  if (typeof navigator !== "undefined") {
    const platform = `${navigator.platform ?? ""} ${navigator.userAgent ?? ""}`;
    if (/mac|darwin/i.test(platform)) return "darwin";
    if (/win/i.test(platform)) return "windows";
  }
  return "linux";
}

export function buildMarkdownServerConfigFields(
  snapshot: DesktopAvailableEditorsSnapshot,
  os: ExecutionEnvironmentPlatformOs = detectPlatformOs(),
): MarkdownServerConfigFields {
  const hasFileManager = snapshot.editors.includes("file-manager");
  return {
    isMacOS: os === "darwin",
    pullRequestsEnabled: false,
    availableEditors: snapshot.editors.length > 0 ? snapshot.editors : NO_MARKDOWN_EDITORS,
    revealInFileManagerLabel: hasFileManager
      ? snapshot.revealKind !== null
        ? revealInFileExplorerLabelForKind(snapshot.revealKind)
        : revealInFileExplorerLabelForOs(os)
      : undefined,
  };
}

function sameMarkdownServerConfigFields(
  a: MarkdownServerConfigFields,
  b: MarkdownServerConfigFields,
): boolean {
  return (
    a.isMacOS === b.isMacOS &&
    a.pullRequestsEnabled === b.pullRequestsEnabled &&
    a.revealInFileManagerLabel === b.revealInFileManagerLabel &&
    a.availableEditors.length === b.availableEditors.length &&
    a.availableEditors.every((editor, index) => editor === b.availableEditors[index])
  );
}

export const markdownServerConfigFieldsAtom = Atom.family((environmentId: EnvironmentId | null) =>
  Atom.make((get): MarkdownServerConfigFields => {
    const os = detectPlatformOs();
    if (environmentId === null) {
      return {
        isMacOS: os === "darwin",
        pullRequestsEnabled: false,
        availableEditors: NO_MARKDOWN_EDITORS,
        revealInFileManagerLabel: undefined,
      };
    }
    const initial = buildMarkdownServerConfigFields(readDesktopAvailableEditorsSnapshot(), os);
    let live = true;
    get.addFinalizer(() => {
      live = false;
    });
    void loadDesktopAvailableEditors().then((loaded) => {
      if (!live) return;
      const next = buildMarkdownServerConfigFields(loaded, detectPlatformOs());
      if (!sameMarkdownServerConfigFields(initial, next)) {
        get.setSelf(next);
      }
    });
    return initial;
  }).pipe(Atom.withLabel("markdown-server-config-fields")),
);
