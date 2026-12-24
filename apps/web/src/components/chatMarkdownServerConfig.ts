// Seam (lane F, wp7 / Wave 3-3): replaces v1 apps/web/src/components/chatMarkdownServerConfig.ts @916b5cc.
// Exposes live desktop editor availability, platform (`isMacOS`), and file-manager reveal label from window.goat2Desktop.
// pullRequestsEnabled follows the host's forge capability (host_status.forge), as v1 reads the environment's
// pullRequests capability (chatMarkdownServerConfig.ts @916b5cc): with it, a pull request link in a message gets v1's
// hover card (lane goat2_pr_presentation_parity S5, seam pullRequest/PullRequestLinkPreview.tsx).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EditorId, EnvironmentId, ExecutionEnvironmentPlatformOs } from "@goat2/contracts";
import { Atom } from "effect/reactivity";
import {
  revealInFileExplorerLabelForKind,
  revealInFileExplorerLabelForOs,
} from "./preview/fileExplorerLabel";
import {
  loadDesktopAvailableEditors,
  readDesktopAvailableEditorsSnapshot,
  type DesktopAvailableEditorsSnapshot,
} from "../state/shell";
import { timelineHostAtom } from "../timeline/hostItems";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { subscribeWebLocale } from "../i18n/index.ts";

export interface MarkdownServerConfigFields {
  readonly isMacOS: boolean;
  readonly pullRequestsEnabled: boolean;
  readonly availableEditors: ReadonlyArray<EditorId>;
  readonly revealInFileManagerLabel: string | undefined;
}

const NO_MARKDOWN_EDITORS: ReadonlyArray<EditorId> = [];

function detectPlatformOs(): ExecutionEnvironmentPlatformOs {
  if (typeof window !== "undefined") {
    const desktopPlatform = window.goat2Desktop?.platform;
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
  pullRequestsEnabled = false,
): MarkdownServerConfigFields {
  const hasFileManager = snapshot.editors.includes("file-manager");
  return {
    isMacOS: os === "darwin",
    pullRequestsEnabled,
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
    let snapshot = readDesktopAvailableEditorsSnapshot();
    let forge = false;
    let current = buildMarkdownServerConfigFields(snapshot, os, forge);
    let live = true;
    const update = () => {
      if (!live) return;
      const next = buildMarkdownServerConfigFields(snapshot, detectPlatformOs(), forge);
      if (!sameMarkdownServerConfigFields(current, next)) {
        current = next;
        get.setSelf(next);
      }
    };
    // The timeline host lives in the app registry (installTimelineHost, in a layout effect that can run after the first
    // markdown render); a component's own registry may not hold it. Follow the app registry's host as it is installed or
    // replaced, and the host's forge capability.
    let watchedClient: unknown;
    let stopForge: (() => void) | null = null;
    const watchHost = () => {
      if (!live) return;
      const client = get(timelineHostAtom) ?? appAtomRegistry.get(timelineHostAtom);
      if (client === watchedClient) return;
      watchedClient = client;
      stopForge?.();
      stopForge = null;
      forge = false;
      if (client !== null && typeof client.watchForgeCapability === "function") {
        stopForge = client.watchForgeCapability((flag) => {
          forge = flag === true;
          update();
        });
      }
      update();
    };
    watchHost();
    const stopHost = appAtomRegistry.subscribe(timelineHostAtom, watchHost);
    // The reveal label is in the interface language.
    const stopLocale = subscribeWebLocale(update);
    get.addFinalizer(() => {
      live = false;
      stopHost();
      stopLocale();
      stopForge?.();
    });
    void loadDesktopAvailableEditors().then((loaded) => {
      snapshot = loaded;
      update();
    });
    return current;
  }).pipe(Atom.withLabel("markdown-server-config-fields")),
);
