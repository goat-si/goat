// GOAT Artifacts P1-D: one artifact, in the right panel or the Artifacts well (docs/design/artifacts-p1d.md section 3).
// Header: title, owning machine, a vN picker and Preview | Code | Diff; an older version offers "Restore as vN+1",
// which writes a new latest version with that text (history is never rewritten). The record comes from the live
// feed, so a new version written anywhere (an agent, another window, another machine) shows up here.
import { useEffect, useId, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { ARTIFACT_MAX_PINNED_VERSIONS, artifactPinToggle, isArtifactPinLimitReason } from "@goat2/client";
import type { ArtifactRecord } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { useWebT } from "../i18n/index.ts";
import { useLatestRef, useStableCallback } from "../lib/useLatest.ts";
import { consumeEscape, escapeOwnedAbove, isNonBlockingOverlay, MODAL_SELECTOR } from "../ui-state/escapeStack.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import { keptPlace, unlessChanged, useKeptText } from "../ui-state/keptText.ts";
import { ArtifactFrame } from "./ArtifactFrame.tsx";
import { deleteArtifact, getArtifact, markArtifactOpened, readArtifactText, renameArtifact, restoreArtifactVersion, saveArtifactToWorkspace, setArtifactStarred, setArtifactVersionPinned, updateArtifactText, useArtifactsFeed, type ArtifactDetail, type ArtifactRef } from "./api.ts";
import { servesArtifactLibrary } from "../host/artifacts.ts";
import { ArtifactDiffView } from "./ArtifactDiffView.tsx";
import { ArtifactCopyIcon, ArtifactDownloadIcon, ArtifactKindIcon, ArtifactMoreIcon, ArtifactPinIcon, ArtifactStarIcon } from "./ArtifactIcons.tsx";
import { ArtifactMachineOffline, isMachineOfflineReason } from "./ArtifactMachineOffline.tsx";
import { artifactFilename } from "./artifactDownload.ts";
import { downloadArtifactPng, serializeRenderedSvg } from "./artifactPng.ts";
import { openArtifactSourceThread, openInArtifacts, requestArtifactRevision } from "./navigation.ts";
import { clearArtifactPaletteTarget, setArtifactPaletteTarget, type ArtifactPaletteAction } from "./artifactPalette.ts";
import { ArtifactCanvas } from "./ArtifactCanvas.tsx";
import { artifactZoomKey, artifactZooms, documentZoom, useArtifactZoom, type ZoomDirection } from "./artifactZoom.ts";
import { PanelZoomControl } from "../rightPanel/PanelZoomControl.tsx";
import { artifactCodeLanguage, artifactLineCount, comparesVisually, fenced, previewMarkdown, svgDataUrl } from "./artifactPresentation.ts";
import type { SavedCopyFallbackProps } from "./offline/SavedCopyFallback.tsx";
import { keepOpenedArtifact } from "./offline/deferredCopies.ts";
import { deferredSurface } from "../deferredSurface.ts";
import { isHostedWeb } from "../hosted/hostedHttp.ts";
import { connectedHostName } from "./artifactMachines.ts";
import "./artifacts.css";

// Not part of the panel's own chunk: sharing, and the copy shown while a machine is offline. Without its chunk the share
// button is not there, and an artifact out of reach says only that.
const ArtifactShareControl = deferredSurface(() => import("./share/ArtifactShareControl.tsx").then((m) => m.ArtifactShareControl), { failed: () => null });
const noSavedCopy = ({ children }: SavedCopyFallbackProps) => children;
const SavedCopyFallback = deferredSurface(() => import("./offline/SavedCopyFallback.tsx").then((m) => m.SavedCopyFallback), { pending: noSavedCopy, failed: noSavedCopy });

interface ArtifactDraft { readonly text: string; /** The version it began from. */ readonly base: number }

export type ArtifactViewerTab = "preview" | "code" | "diff";
/** Preview width of an HTML artifact: the pane's own width, or a phone's (390 px) centered in it. */
export type ArtifactViewport = "desktop" | "mobile";
/** How Compare shows two versions: changed lines, or both previews side by side (kinds with a preview). */
export type ArtifactCompareMode = "lines" | "visual";

const KIND_LABEL_KEYS = {
  html: "artifacts.filterKind.html",
  markdown: "artifacts.filterKind.markdown",
  svg: "artifacts.filterKind.svg",
  mermaid: "artifacts.filterKind.mermaid",
  chart_json: "artifacts.filterKind.chart_json",
  code: "artifacts.filterKind.code",
} as const;

function newRequestKey(): string {
  return "ui-artifact-" + (globalThis.crypto?.randomUUID?.() ?? String(Date.now()) + "-" + String(Math.random()).slice(2));
}

export interface ArtifactViewerProps {
  readonly client: HostClient;
  readonly artifact: ArtifactRef;
  /** The live record from the feed; null until it is known (the viewer reads it once itself). */
  readonly record: ArtifactRecord | null;
  /** The owning machine's name when it is another machine. */
  readonly machineLabel: string | null;
  readonly placement: "panel" | "well";
  /** The panel whose tab this is (a thread): each tab keeps its own zoom level. */
  readonly panelId?: string | undefined;
  /** Header actions of the place that shows the viewer, after its own. */
  readonly actions?: ReactNode;
  /** Draws Markdown (and fenced code, Mermaid, chart-json) with the chat's renderer inside a [data-v1] boundary. */
  readonly renderMarkdown: (text: string) => ReactNode;
  /** The version to show first (a timeline chip's); absent or null shows the latest. */
  readonly initialVersion?: number | null;
  /** The fleet says the owning machine is not online: show it as offline without waiting for a timeout. */
  readonly machineOffline?: boolean;
  readonly deleted?: boolean;
  readonly confirmDelete: (message: string, options: { variant: "destructive"; initialFocus: "cancel" }) => Promise<boolean>;
}

type TextState = { readonly version: number; readonly text: string } | { readonly version: number; readonly error: string; readonly reason: string | null };

function ArtifactPaletteBridge({ perform }: { readonly perform: (action: ArtifactPaletteAction) => void }) {
  const current = useLatestRef(perform);
  // ratchet-allow react-effect-hooks -- Register the mounted viewer's current actions with the command palette.
  useEffect(() => {
    const target = { perform: (action: ArtifactPaletteAction) => current.current(action) };
    setArtifactPaletteTarget(target);
    return () => clearArtifactPaletteTarget(target);
  }, [current]);
  return null;
}

function useVersionText(client: HostClient, artifact: ArtifactRef, version: number | null, wanted: boolean, attempt: number): TextState | null {
  const [state, setState] = useState<TextState | null>(null);
  const cache = useRef(new Map<string, string>());
  const key = artifact.artifactId + "@" + (artifact.machine?.nodeId ?? "") + "#" + String(version);
  // key names the artifact, machine and version: a new artifact object for the same one reads nothing again.
  const artifactRef = useLatestRef(artifact);

  // oxlint-disable-next-line goat/react-effect-budget -- Reads one version's text from the host (or another machine) when a tab needs it.
  useEffect(() => {
    if (!wanted || version === null) return;
    const hit = cache.current.get(key);
    if (hit !== undefined) { setState({ version, text: hit }); return; }
    let cancelled = false;
    void readArtifactText(client, artifactRef.current, version).then((answer) => {
      if (cancelled) return;
      if (answer.ok) { cache.current.set(key, answer.value.text); setState({ version, text: answer.value.text }); }
      else setState({ version, error: answer.message, reason: answer.reason });
    });
    return () => { cancelled = true; };
  }, [client, key, version, wanted, attempt, artifactRef]);
  return state && state.version === version ? state : null;
}

export function ArtifactViewer(props: ArtifactViewerProps) {
  const { client, artifact, record } = props;
  const webT = useWebT();
  const helpId = useId();
  const [detail, setDetail] = useState<ArtifactDetail | null>(null);
  /** The artifact this viewer has reported as opened: once each time it shows one. */
  const openedRef = useRef<string | null>(null);
  const feed = useArtifactsFeed(client);
  const hasLibrary = servesArtifactLibrary(feed, artifact.machine);
  const viewerRoot = useRef<HTMLDivElement | null>(null);
  const [loadError, setLoadError] = useState<{ readonly message: string; readonly reason: string | null } | null>(null);
  const [selected, setSelected] = useState<number | null>(props.initialVersion ?? null);
  // Retry after the owning machine was out of reach: every read runs again.
  const [attempt, setAttempt] = useState(0);
  // An edit waits for its artifact while the viewer shows another one or is closed; it opens on it again. Until something
  // is typed the opened text is only this viewer's.
  const [keptDraft, keepDraftText] = useKeptText<ArtifactDraft>(keptPlace("artifact", artifact.machine?.nodeId, artifact.artifactId));
  const [openedDraft, setOpenedDraft] = useState<ArtifactDraft | null>(null);
  const draft = keptDraft ?? openedDraft;
  const setDraft = (next: ArtifactDraft | null) => { keepDraftText(undefined); setOpenedDraft(next); };
  const [tab, setTab] = useState<ArtifactViewerTab>(keptDraft ? "code" : "preview");
  const [viewport, setViewport] = useState<ArtifactViewport>("desktop");
  const [compareMode, setCompareMode] = useState<ArtifactCompareMode>("lines");
  const [base, setBase] = useState<number | null>(null);
  const [restoring, setRestoring] = useState(false);
  const [pinning, setPinning] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState<string | null>(null);
  const [renameError, setRenameError] = useState<string | null>(null);
  const [deletedLocally, setDeletedLocally] = useState(false);
  const [busy, setBusy] = useState(false);
  const [starOverride, setStarOverride] = useState<boolean | null>(null);
  const [conflict, setConflict] = useState(false);
  const [latestText, setLatestText] = useState<string | null>(null);
  const [latestBase, setLatestBase] = useState<number | null>(null);
  const [copied, setCopied] = useState(false);
  const [workspacePath, setWorkspacePath] = useState<string | null>(null);
  const [overwrite, setOverwrite] = useState(false);
  const [moreOpen, setMoreOpen] = useState(false);
  const moreMenuRef = useRef<HTMLDetailsElement | null>(null);
  const workspaceKey = useRef<string | null>(null);
  const imeRenameForm = useImeSafeFormProps();
  const imeWorkspaceForm = useImeSafeFormProps({
    onKeyDown(e) {
      if (e.key !== "Escape" || e.defaultPrevented || isImeComposingEvent(e)) return;
      consumeEscape(e);
      if (busy) return;
      setWorkspacePath(null);
      setOverwrite(false);
      workspaceKey.current = null;
    },
  });
  const updateKey = useRef<string | null>(null);
  const deleteKey = useRef<string | null>(null);
  const restoreKey = useRef<{ readonly at: string; readonly key: string } | null>(null);
  const machineKey = artifact.machine?.nodeId ?? "";
  const liveVersion = record?.latestVersion ?? null;
  const zoomKey = artifactZoomKey(props.panelId ?? "", machineKey, artifact.artifactId);
  const zoomLevel = useArtifactZoom(zoomKey).level;
  const zoomPage = useStableCallback((direction: ZoomDirection) => artifactZooms.step(zoomKey, direction, false));
  // The artifact is named by its id and machineKey: a new object for the same artifact reads nothing again.
  const artifactRef = useLatestRef(artifact);
  const keptDraftRef = useLatestRef(keptDraft);

  // oxlint-disable-next-line goat/react-effect-budget -- A feed update supersedes the optimistic star shown after a command.
  useEffect(() => { setStarOverride(null); }, [record?.starred, artifact.artifactId, machineKey]);

  // oxlint-disable-next-line goat/react-effect-budget -- Never carry a draft or delete confirmation into another artifact.
  useEffect(() => {
    setOpenedDraft(null); if (keptDraftRef.current) setTab("code"); setConflict(false); setLatestText(null); setLatestBase(null); setRenameDraft(null); setRenameError(null);
    setDeletedLocally(false); setNotice(null); setWorkspacePath(null); setOverwrite(false); setMoreOpen(false);
    if (moreMenuRef.current) moreMenuRef.current.open = false;
    updateKey.current = null; deleteKey.current = null; workspaceKey.current = null;
  }, [artifact.artifactId, machineKey, keptDraftRef]);

  // oxlint-disable-next-line goat/react-effect-budget -- Dismiss the More <details> menu on outside pointerdown and IME-safe Escape with summary focus restoration.
  useEffect(() => {
    if (!moreOpen) return;
    const closeMenu = (restoreFocus: boolean) => {
      const details = moreMenuRef.current;
      if (details) {
        details.open = false;
        if (restoreFocus) details.querySelector<HTMLElement>("summary")?.focus();
      }
      setMoreOpen(false);
    };
    const onPointerDown = (event: PointerEvent) => {
      const details = moreMenuRef.current;
      if (!details) return;
      if (event.target instanceof Node && details.contains(event.target)) return;
      closeMenu(false);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented || isImeComposingEvent(event)) return;
      const details = moreMenuRef.current;
      if (details) {
        for (const modal of document.querySelectorAll(MODAL_SELECTOR)) {
          if (!isNonBlockingOverlay(modal) && !details.contains(modal) && !modal.contains(details)) return;
        }
      }
      consumeEscape(event);
      closeMenu(true);
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [moreOpen]);

  // oxlint-disable-next-line goat/react-effect-budget -- Reads the artifact's versions again whenever the live feed reports a new latest version.
  useEffect(() => {
    let cancelled = false;
    void getArtifact(client, artifactRef.current).then((answer) => {
      if (cancelled) return;
      if (answer.ok) {
        setDetail(answer.value); setLoadError(null);
        keepOpenedArtifact(client, artifactRef.current, answer.value.artifact);
        const shownNow = artifact.artifactId + "@" + machineKey;
        if (openedRef.current !== shownNow && hasLibrary) {
          openedRef.current = shownNow;
          void markArtifactOpened(client, artifactRef.current);
        }
      } else setLoadError({ message: answer.message, reason: answer.reason });
    });
    return () => { cancelled = true; };
  }, [client, artifact.artifactId, machineKey, liveVersion, attempt, artifactRef, hasLibrary]);

  const current = record ?? detail?.artifact ?? null;
  const latest = Math.max(current?.latestVersion ?? 0, detail?.artifact.latestVersion ?? 0);
  const versions = detail?.versions ?? [];
  const shown = selected !== null && versions.some((v) => v.version === selected) ? selected : latest > 0 ? latest : null;
  // oxlint-disable-next-line goat/react-effect-budget -- The copied indicator applies only to the shown version.
  useEffect(() => { setCopied(false); }, [artifact.artifactId, machineKey, shown]);
  // oxlint-disable-next-line goat/react-effect-budget -- Keyboard navigation ignores editing controls.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if ((event.key !== "[" && event.key !== "]") || event.altKey || event.metaKey || event.ctrlKey || event.shiftKey || event.defaultPrevented || isImeComposingEvent(event) || draft || escapeOwnedAbove(event.target)) return;
      const target = event.target;
      if (target instanceof HTMLElement && (target.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(target.tagName))) return;
      const sorted = versions.map((v) => v.version).sort((a, b) => a - b);
      const index = shown === null ? -1 : sorted.indexOf(shown);
      const next = sorted[index + (event.key === "[" ? -1 : 1)];
      if (next === undefined) return;
      event.preventDefault();
      setSelected(next === latest ? null : next);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [versions, shown, latest, draft]);
  const older = versions.filter((v) => shown !== null && v.version < shown).map((v) => v.version);
  const diffBase = base !== null && base !== shown && versions.some((v) => v.version === base) ? base : (older[0] ?? null);
  const kind = current?.kind ?? "code";
  const framed = kind === "html";
  const wantText = tab !== "preview" || !framed;
  const text = useVersionText(client, artifact, shown, wantText, attempt);
  const baseText = useVersionText(client, artifact, diffBase, tab === "diff", attempt);
  const remote = artifact.machine !== null;
  // On the hosted web the connected machine is another device, too.
  const offline = (remote || isHostedWeb()) && (
    props.machineOffline === true ||
    isMachineOfflineReason(loadError?.reason) ||
    (text !== null && "error" in text && isMachineOfflineReason(text.reason))
  );
  // Nothing of this version is here yet and its machine is out of reach: say so instead of an error or a blank frame.
  const unreachable = offline && (detail === null || (wantText && text !== null && "error" in text));
  // SVG and Mermaid are drawn on the canvas, which has its own zoom control; everything else zooms as a page.
  const onCanvas = tab === "preview" && (kind === "svg" || kind === "mermaid") && current !== null && !unreachable;
  const pageZoom = onCanvas ? 1 : documentZoom(zoomLevel);
  const zoomed = {
    "data-artifact-zoom-key": zoomKey,
    "data-artifact-zoom-canvas": onCanvas ? "" : undefined,
    "data-zoomed": pageZoom === 1 ? undefined : "",
    style: pageZoom === 1 ? undefined : { "--artifact-zoom": pageZoom } as CSSProperties,
  };
  const machineLabel = props.machineLabel ?? artifact.machine?.name ?? artifact.machine?.nodeId ?? connectedHostName();
  const retry = () => { setLoadError(null); setAttempt((n) => n + 1); };
  const offlineState = (
    <SavedCopyFallback key={artifact.artifactId + "@" + machineKey} machine={artifact.machine} artifactId={artifact.artifactId} renderMarkdown={props.renderMarkdown} onZoom={zoomPage}
      actions={<>{current ? null : <PanelZoomControl level={pageZoom} onZoom={zoomPage} />}<button className="artifact-action artifact-ghost" type="button" data-artifact-offline-retry="" onClick={retry}>{webT("artifacts.offline.retry")}</button></>}>
      <ArtifactMachineOffline machineLabel={machineLabel} onRetry={retry} />
    </SavedCopyFallback>
  );

  if (props.deleted || deletedLocally) {
    return <div className="artifact-viewer" data-artifact-viewer="" data-placement={props.placement}><div className="artifact-viewer-empty" role="status">{webT("artifacts.viewer.deleted")}</div></div>;
  }

  if (!current) {
    return (
      <div className="artifact-viewer" data-artifact-viewer="" data-placement={props.placement} {...zoomed}>
        {offline ? offlineState : <div className="artifact-viewer-empty" role="status">{loadError?.message ?? webT("artifacts.viewer.loading")}</div>}
      </div>
    );
  }

  const restore = async () => {
    if (shown === null || shown >= latest) return;
    const at = String(shown) + ":" + String(latest);
    if (restoreKey.current?.at !== at) restoreKey.current = { at, key: newRequestKey() };
    setRestoring(true);
    setNotice(null);
    const answer = await restoreArtifactVersion(client, artifact, shown, latest, restoreKey.current.key);
    setRestoring(false);
    if (!answer.ok) {
      setNotice(answer.reason === "version_conflict" ? webT("artifacts.viewer.restoreConflict") : answer.message);
      return;
    }
    restoreKey.current = null;
    setSelected(null);
    setDetail((d) => (d ? { artifact: answer.value.artifact, versions: [answer.value.version, ...d.versions.filter((v) => v.version !== answer.value.version.version)] } : d));
    setNotice(webT("artifacts.viewer.restored", { from: shown, to: answer.value.version.version }));
  };

  const rename = async () => {
    const title = renameDraft?.trim() ?? "";
    if (!title || [...title].length > 200 || /\p{Cc}/u.test(title)) { setRenameError(webT("artifacts.actions.invalidTitle")); return; }
    setBusy(true);
    const answer = await renameArtifact(client, artifact, title);
    setBusy(false);
    if (answer.ok) { setDetail(answer.value); setRenameDraft(null); setRenameError(null); }
    else setRenameError(answer.message);
  };
  const remove = async () => {
    if (busy) return;
    if (!deleteKey.current) deleteKey.current = newRequestKey();
    setBusy(true);
    const answer = await deleteArtifact(client, artifact, latest, deleteKey.current);
    setBusy(false);
    if (answer.ok) setDeletedLocally(true);
    else { setNotice(answer.message); if (answer.reason === "version_conflict") deleteKey.current = null; }
  };
  const confirmRemove = async () => {
    if (busy) return;
    const message = webT("artifacts.actions.deleteConfirm", { title: current.title, count: current.versionCount ?? versions.length });
    if (await props.confirmDelete(message, { variant: "destructive", initialFocus: "cancel" })) await remove();
  };
  const toggleStar = async () => {
    if (busy) return;
    const starred = !(starOverride ?? current.starred ?? false);
    setBusy(true);
    const answer = await setArtifactStarred(client, artifact, starred);
    setBusy(false);
    if (answer.ok) { setStarOverride(starred); setDetail(answer.value); }
    else setNotice(answer.message);
  };
  const saveDraft = async () => {
    if (!draft || busy) return;
    if (!updateKey.current) updateKey.current = newRequestKey();
    setBusy(true);
    const answer = await updateArtifactText(client, artifact, draft.base, draft.text, updateKey.current);
    setBusy(false);
    if (answer.ok) {
      setDetail((d) => d ? { artifact: answer.value.artifact, versions: [answer.value.version, ...d.versions] } : d);
      keepDraftText(unlessChanged(keptDraft)); setOpenedDraft(null); setConflict(false); setLatestText(null); setLatestBase(null); setSelected(null); updateKey.current = null;
    } else if (answer.reason === "version_conflict") { setConflict(true); setLatestText(null); updateKey.current = null; }
    else setNotice(answer.message);
  };
  const openLatest = async () => {
    const answer = await getArtifact(client, artifact);
    if (!answer.ok) { setNotice(answer.message); return; }
    const latestAnswer = await readArtifactText(client, artifact, answer.value.artifact.latestVersion);
    if (!latestAnswer.ok) { setNotice(latestAnswer.message); return; }
    setDetail(answer.value);
    setSelected(null);
    // Show the latest beside the draft; the draft's base moves only when the person chooses (useLatest, keepDraft).
    setLatestBase(answer.value.artifact.latestVersion);
    setLatestText(latestAnswer.value.text);
  };
  const useLatest = () => {
    if (latestText === null || latestBase === null) return;
    setDraft({ base: latestBase, text: latestText });
    setConflict(false); setLatestText(null); setLatestBase(null); updateKey.current = null;
  };
  const keepDraft = () => {
    if (latestBase === null) return;
    keepDraftText((d) => d && { ...d, base: latestBase });
    setOpenedDraft((d) => d && { ...d, base: latestBase });
    setConflict(false); setLatestText(null); setLatestBase(null); updateKey.current = null;
  };
  const sourceAction = async (action: "copy" | "download") => {
    if (shown === null) return;
    const answer = await readArtifactText(client, artifact, shown);
    if (!answer.ok) { setNotice(answer.message); return; }
    try {
      if (action === "copy") { await navigator.clipboard.writeText(answer.value.text); setCopied(true); }
      else {
        const url = URL.createObjectURL(new Blob([answer.value.text], { type: "text/plain;charset=utf-8" }));
        const link = document.createElement("a"); link.href = url; link.download = artifactFilename(kind, current.title); link.click();
        window.setTimeout(() => URL.revokeObjectURL(url), 1000);
      }
    } catch (error) { setNotice(error instanceof Error ? error.message : String(error)); }
  };
  const saveWorkspace = async (replace: boolean) => {
    if (!current.threadId || !workspacePath || shown === null || busy) return;
    if (!workspaceKey.current) workspaceKey.current = newRequestKey();
    setBusy(true);
    const answer = await saveArtifactToWorkspace(client, artifact, { threadId: current.threadId, path: workspacePath, version: shown, overwrite: replace }, workspaceKey.current);
    setBusy(false);
    // The path the file landed at stays in the viewer's notice row. A toast was tried and dropped: it sat over the
    // header's More menu for its whole lifetime (e2e/artifacts-lifecycle.spec.ts "confirms workspace overwrite").
    if (answer.ok) { setNotice(webT("artifacts.actions.savedWorkspace", { path: answer.value.path })); setWorkspacePath(null); setOverwrite(false); workspaceKey.current = null; }
    else if (answer.reason === "file_exists") { setOverwrite(true); workspaceKey.current = null; }
    else setNotice(answer.message);
  };
  const exportPng = async () => {
    if (shown === null) return;
    try {
      let svg: string;
      if (kind === "svg") {
        const answer = await readArtifactText(client, artifact, shown);
        if (!answer.ok) { setNotice(answer.message); return; }
        svg = answer.value.text;
      } else {
        const rendered = viewerRoot.current?.querySelector<SVGElement>(kind === "chart_json" ? "[data-artifact-body] [data-chart-json] svg[role='img']" : "[data-artifact-body] svg[aria-roledescription], [data-artifact-body] svg[id^='mermaid']");
        if (!rendered) { setNotice(webT("artifacts.actions.exportFailed")); return; }
        svg = serializeRenderedSvg(rendered);
      }
      await downloadArtifactPng(svg, current.title);
    } catch { setNotice(webT("artifacts.actions.exportFailed")); }
  };
  const revise = () => {
    const threadId = current.threadId ?? null;
    const reference = JSON.stringify({ title: current.title, artifactId: current.artifactId, version: shown });
    const prompt = webT("artifacts.actions.revisionPrompt", { reference });
    requestArtifactRevision(threadId, artifact.machine, prompt);
  };

  // Retention pin of the shown version (artifact_set_pinned); the same rule as the phone's Artifacts.
  const pin = shown === null || versions.length === 0 ? null : artifactPinToggle(versions, shown, !offline);
  const togglePin = async () => {
    if (shown === null || pin === null || pin.disabled || pinning) return;
    setPinning(true);
    setNotice(null);
    const answer = await setArtifactVersionPinned(client, artifact, shown, pin.action === "pin");
    setPinning(false);
    if (answer.ok) setDetail(answer.value);
    else setNotice(isArtifactPinLimitReason(answer.reason) ? webT("artifacts.viewer.pinLimit", { max: ARTIFACT_MAX_PINNED_VERSIONS }) : answer.message);
  };
  const pinnedVersions = new Set(versions.filter((v) => v.pinned).map((v) => v.version));

  // The Code view's language (a code artifact's comes from its title), and the two ways Compare can read.
  const language = artifactCodeLanguage(kind, current.title);
  const visualCompare = compareMode === "visual" && comparesVisually(kind);
  /** One version as the reader sees it (Compare and the canvas): the drawing, or the chat renderer's Markdown. */
  const previewBody = (version: number, source: string): ReactNode => {
    if (kind === "svg") return <img className="artifact-svg" alt={current.title} src={svgDataUrl(source)} draggable={false} />;
    return <div className="artifact-preview-text" data-artifact-text="">{props.renderMarkdown(previewMarkdown(kind, source) ?? source)}</div>;
  };
  const sortedVersions = (versions.length > 0 ? versions.map((v) => v.version) : shown !== null ? [shown] : []).toSorted((a, b) => a - b);
  const shownIndex = shown === null ? -1 : sortedVersions.indexOf(shown);
  const olderVersion = shownIndex > 0 ? sortedVersions[shownIndex - 1] ?? null : null;
  const newerVersion = shownIndex >= 0 ? sortedVersions[shownIndex + 1] ?? null : null;
  const codeText = text !== null && !("error" in text) ? text.text : null;

  let body: ReactNode;
  if (unreachable) body = offlineState;
  else if (shown === null) body = <div className="artifact-viewer-empty" role="status">{webT("artifacts.viewer.loading")}</div>;
  else if (tab === "preview" && framed) {
    body = (
      <div className="artifact-viewport" data-artifact-viewport="" data-viewport={viewport}>
        <ArtifactFrame key={attempt} client={client} artifact={artifact} version={shown} title={current.title} storage={current.capabilities.storage} ai={feed.ai && current.capabilities.ai} machineOffline={offlineState} onZoom={zoomPage} />
      </div>
    );
  } else if (tab === "code" && draft) {
    // One toolbar (the conflict and its recovery on the left, Cancel and Save on the right), the latest text when the
    // person asked for it, then the draft filling the rest of the body.
    body = <div className="artifact-viewer-scroll artifact-edit">
      <div className="artifact-edit-bar">
        {conflict && latestText === null ? <div className="artifact-edit-conflict" data-artifact-conflict="" role="status"><span>{webT("artifacts.viewer.restoreConflict")}</span><button className="artifact-action artifact-ghost" type="button" onClick={() => void openLatest()}>{webT("artifacts.actions.openLatest")}</button></div> : null}
        <span className="artifact-header-spacer" />
        <button className="artifact-action artifact-ghost" type="button" onClick={() => { setDraft(null); setConflict(false); setLatestText(null); setLatestBase(null); updateKey.current = null; }}>{webT("artifacts.actions.cancel")}</button>
        <button className="artifact-primary" type="button" data-artifact-save="" disabled={busy || conflict} onClick={() => void saveDraft()}>{webT("artifacts.actions.save")}</button>
      </div>
      {latestText !== null ? <div className="artifact-edit-latest" data-artifact-latest="">
        <div className="artifact-edit-latest-head"><strong>{webT("artifacts.actions.latestContent")}</strong><span className="artifact-header-spacer" />
          <button className="artifact-action artifact-ghost" type="button" data-artifact-use-latest="" onClick={useLatest}>{webT("artifacts.actions.useLatest")}</button>
          <button className="artifact-action artifact-ghost" type="button" data-artifact-keep-draft="" onClick={keepDraft}>{webT("artifacts.actions.keepDraft", { version: latestBase ?? 0 })}</button>
        </div>
        <pre>{latestText}</pre>
      </div> : null}
      <textarea data-artifact-draft="" aria-label={webT("artifacts.actions.edit")} spellCheck={false} value={draft.text} onChange={(e) => { keepDraftText({ ...draft, text: e.target.value }); updateKey.current = null; }} />
    </div>;
  } else if (!text) body = <div className="artifact-viewer-empty" role="status">{webT("artifacts.viewer.loading")}</div>;
  else if ("error" in text) body = <div className="artifact-viewer-empty" role="alert">{text.error}</div>;
  else if (tab === "diff") {
    if (diffBase === null) body = <div className="artifact-viewer-empty" role="status">{webT("artifacts.viewer.noOlderVersion")}</div>;
    else if (!baseText) body = <div className="artifact-viewer-empty" role="status">{webT("artifacts.viewer.loading")}</div>;
    else if ("error" in baseText) body = <div className="artifact-viewer-empty" role="alert">{baseText.error}</div>;
    else if (visualCompare) {
      // Both versions as the reader sees them, older on the left; each pane scrolls on its own.
      const pane = (side: "old" | "new", version: number, source: string) => (
        <section className="artifact-compare-pane" data-artifact-compare-pane={side} aria-label={webT("artifacts.viewer.version", { version })}>
          <header className="artifact-compare-pane-head">
            <span className="artifact-version-chip">{webT("artifacts.viewer.version", { version })}</span>
            {version === latest ? <span className="artifact-compare-pane-note">{webT("artifacts.viewer.latestMark")}</span> : null}
          </header>
          <div className="artifact-compare-pane-body">{previewBody(version, source)}</div>
        </section>
      );
      body = <div className="artifact-compare" data-artifact-compare="">{pane("old", diffBase, baseText.text)}{pane("new", shown, text.text)}</div>;
    }
    else body = <ArtifactDiffView oldText={baseText.text} newText={text.text} oldVersion={diffBase} newVersion={shown} />;
  } else if (onCanvas) {
    body = <ArtifactCanvas label={current.title} zoomKey={zoomKey}>{previewBody(shown, text.text)}</ArtifactCanvas>;
  } else {
    const markdown = tab === "preview" ? previewMarkdown(kind, text.text) : null;
    body = tab === "code" || kind === "code" || markdown === null ? (
      <div className="artifact-viewer-scroll" data-artifact-text="">
        <div className="artifact-code" data-artifact-code="" data-language={language}>{props.renderMarkdown(fenced(text.text, language === "mermaid" ? "mermaid-source" : language))}</div>
      </div>
    ) : (
      <div className="artifact-viewer-scroll" data-artifact-text="">{props.renderMarkdown(markdown)}</div>
    );
  }

  const tabs: readonly ArtifactViewerTab[] = ["preview", "code", "diff"];
  const starred = starOverride ?? current.starred ?? false;
  const pinLabel = pin === null ? "" : webT(pin.action === "pin" ? "artifacts.viewer.pin" : "artifacts.viewer.unpin");
  return (
    <div ref={viewerRoot} className="artifact-viewer" data-artifact-viewer="" data-placement={props.placement} data-artifact-id={current.artifactId} {...zoomed}>
      <ArtifactPaletteBridge perform={(action) => {
        if (action === "rename") { setRenameDraft(current.title); setRenameError(null); }
        else if (action === "star") void toggleStar();
        else if (action === "copy" || action === "download") void sourceAction(action);
        else void confirmRemove();
      }} />
      <div className="artifact-viewer-header">
        <div className="artifact-viewer-title-row" data-zoomed={pageZoom === 1 ? undefined : ""}>
          <span className="artifact-viewer-kind"><ArtifactKindIcon kind={kind} /></span>
          {renameDraft === null ? <h2 className="artifact-viewer-title" data-artifact-title="" onDoubleClick={() => { setRenameDraft(current.title); setRenameError(null); }}>{current.title}</h2> : (
            <form {...imeRenameForm} onSubmit={(e) => { e.preventDefault(); void rename(); }}>
              <input autoFocus data-artifact-rename-input="" aria-label={webT("artifacts.actions.rename")} value={renameDraft} onChange={(e) => setRenameDraft(e.target.value)} onKeyDown={(e) => { if (e.key === "Escape" && !isImeComposingEvent(e)) { consumeEscape(e); setRenameDraft(null); setRenameError(null); } }} />
              {renameError ? <span role="alert" data-artifact-rename-error="">{renameError}</span> : null}
            </form>
          )}
          <span className="artifact-kind-badge" data-artifact-kind-badge="">{kind in KIND_LABEL_KEYS ? webT(KIND_LABEL_KEYS[kind as keyof typeof KIND_LABEL_KEYS]) : kind}</span>
          {/* Version stepper: older and newer around the picker, so v1 -> v2 -> v3 is one click each way. */}
          <span className="artifact-version-stepper" data-artifact-version-stepper="">
            <button type="button" className="artifact-version-step" data-artifact-version-step="older" aria-label={webT("artifacts.viewer.olderVersion")} disabled={olderVersion === null} onClick={() => { if (olderVersion !== null) setSelected(olderVersion === latest ? null : olderVersion); }}>
              <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="m15 6-6 6 6 6" /></svg>
            </button>
            <label className="artifact-version-picker">
              <span className="artifact-sr-only">{webT("artifacts.viewer.versionAria")}</span>
              <select data-artifact-version-picker="" value={shown ?? ""} onChange={(e) => setSelected(Number(e.target.value) === latest ? null : Number(e.target.value))}>
                {(versions.length > 0 ? versions.map((v) => v.version) : shown !== null ? [shown] : []).map((v) => (
                  <option key={v} value={v}>
                    {webT(v === latest ? "artifacts.viewer.versionLatest" : "artifacts.viewer.version", { version: v }) +
                      (pinnedVersions.has(v) ? " · " + webT("artifacts.viewer.pinnedMark") : "")}
                  </option>
                ))}
              </select>
            </label>
            <button type="button" className="artifact-version-step" data-artifact-version-step="newer" aria-label={webT("artifacts.viewer.newerVersion")} disabled={newerVersion === null} onClick={() => { if (newerVersion !== null) setSelected(newerVersion === latest ? null : newerVersion); }}>
              <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="m9 6 6 6-6 6" /></svg>
            </button>
          </span>
          {props.machineLabel ? <span className="artifact-viewer-machine" data-artifact-machine="">{props.machineLabel}</span> : null}
          <span className="artifact-header-spacer" />
          <PanelZoomControl level={pageZoom} onZoom={zoomPage} />
          <div className="artifact-segmented goat2-segmented" role="tablist" aria-label={webT("artifacts.viewer.viewAria")}>
            {tabs.map((t) => (
              <button key={t} type="button" role="tab" aria-selected={tab === t} data-artifact-tab={t} className="artifact-segment goat2-segment" onClick={() => setTab(t)}>
                {webT(t === "preview" ? "artifacts.viewer.preview" : t === "code" ? "artifacts.viewer.code" : "artifacts.viewer.diff")}
              </button>
            ))}
          </div>
          {pin !== null && shown !== null ? (
            <button
              type="button"
              className="artifact-pin artifact-header-secondary"
              data-artifact-pin=""
              aria-pressed={pin.action === "unpin"}
              aria-label={webT(pin.action === "pin" ? "artifacts.viewer.pinAria" : "artifacts.viewer.unpinAria", { version: shown })}
              data-tooltip={pinLabel}
              disabled={pin.disabled || pinning}
              onClick={() => void togglePin()}
            >
              <ArtifactPinIcon size={16} />
              <span className="artifact-sr-only">{pinLabel}</span>
            </button>
          ) : null}
          <button className="artifact-action artifact-icon-action artifact-header-secondary" type="button" data-artifact-star="" aria-pressed={starred} aria-label={webT(starred ? "artifacts.actions.unstar" : "artifacts.actions.star")} data-tooltip={webT(starred ? "artifacts.actions.unstar" : "artifacts.actions.star")} disabled={busy} onClick={() => void toggleStar()}><ArtifactStarIcon filled={starred} /></button>
          <button className="artifact-action artifact-icon-action artifact-header-secondary" type="button" data-artifact-copy="" aria-label={webT(copied ? "artifacts.actions.copied" : "artifacts.actions.copy")} data-tooltip={webT(copied ? "artifacts.actions.copied" : "artifacts.actions.copy")} onClick={() => void sourceAction("copy")}><ArtifactCopyIcon /></button>
          {copied ? <span className="artifact-copy-feedback" role="status">{webT("artifacts.actions.copied")}</span> : null}
          <button className="artifact-action artifact-icon-action artifact-header-secondary" type="button" data-artifact-download="" aria-label={webT("artifacts.actions.download")} data-tooltip={webT("artifacts.actions.download")} onClick={() => void sourceAction("download")}><ArtifactDownloadIcon /></button>
          {feed.shares && !remote && shown !== null ? <ArtifactShareControl key={artifact.artifactId} client={client} artifact={artifact} title={current.title} version={shown} /> : null}
          <details ref={moreMenuRef} className="artifact-actions-menu" onToggle={(event) => setMoreOpen(event.currentTarget.open)} onClick={(event) => { const button = (event.target as HTMLElement).closest("button"); if (button && !button.closest("[data-artifact-menu-zoom]")) { event.currentTarget.open = false; setMoreOpen(false); } }}><summary className="artifact-action artifact-icon-action" aria-label={webT("artifacts.actions.more")} data-tooltip={webT("artifacts.actions.more")}><ArtifactMoreIcon /></summary>
          <div className="artifact-actions-menu-items">
          {/* A narrow viewer (a thread's side panel) folds the header's icon actions in here; a wide one hides these. */}
          {pin !== null && shown !== null ? <button className="artifact-action artifact-menu-compact" type="button" disabled={pin.disabled || pinning} onClick={() => void togglePin()}>{pinLabel}</button> : null}
          <button className="artifact-action artifact-menu-compact" type="button" disabled={busy} onClick={() => void toggleStar()}>{webT(starred ? "artifacts.actions.unstar" : "artifacts.actions.star")}</button>
          <button className="artifact-action artifact-menu-compact" type="button" onClick={() => void sourceAction("copy")}>{webT(copied ? "artifacts.actions.copied" : "artifacts.actions.copy")}</button>
          <button className="artifact-action artifact-menu-compact" type="button" onClick={() => void sourceAction("download")}>{webT("artifacts.actions.download")}</button>
          <div className="artifact-menu-separator artifact-menu-compact" role="separator" />
          {onCanvas ? null : <>
            <div className="artifact-menu-zoom" data-artifact-menu-zoom="" role="group" aria-label={webT("browser.preview.zoom")}>
              <span>{webT("browser.preview.zoom")}</span>
              <button className="artifact-action" type="button" data-artifact-menu-zoom-step="out" aria-label={webT("browser.preview.zoomOut")} onClick={() => zoomPage("out")}><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" aria-hidden="true"><path d="M5 12h14" /></svg></button>
              <button className="artifact-action artifact-menu-zoom-level" type="button" aria-label={String(Math.round(pageZoom * 100)) + "%, " + webT("browser.preview.resetZoom")} onClick={() => zoomPage("reset")}>{String(Math.round(pageZoom * 100)) + "%"}</button>
              <button className="artifact-action" type="button" data-artifact-menu-zoom-step="in" aria-label={webT("browser.preview.zoomIn")} onClick={() => zoomPage("in")}><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" aria-hidden="true"><path d="M12 5v14M5 12h14" /></svg></button>
            </div>
            <div className="artifact-menu-separator" role="separator" />
          </>}
          <button className="artifact-action" type="button" onClick={() => { setRenameDraft(current.title); setRenameError(null); }}>{webT("artifacts.actions.rename")}</button>
          {["svg", "mermaid", "chart_json"].includes(kind) ? <><button className="artifact-action" type="button" data-artifact-export-png="" disabled={kind !== "svg" && tab !== "preview"} aria-describedby={kind !== "svg" && tab !== "preview" ? helpId + "-preview" : undefined} onClick={() => void exportPng()}>{webT("artifacts.actions.exportPng")}</button>{kind !== "svg" && tab !== "preview" ? <span id={helpId + "-preview"}>{webT("artifacts.actions.previewForExport")}</span> : null}</> : null}
          <button className="artifact-action" type="button" data-artifact-save-workspace="" disabled={!current.threadId} aria-describedby={!current.threadId ? helpId + "-thread" : undefined} onClick={() => { setWorkspacePath(artifactFilename(kind, current.title).toLocaleLowerCase().replace(/\s+/g, "-")); setOverwrite(false); }}>{webT("artifacts.actions.saveWorkspace")}</button>
          {!current.threadId ? <span id={helpId + "-thread"}>{webT("artifacts.actions.noThread")}</span> : null}
          {current.threadId ? <button className="artifact-action" type="button" data-artifact-source-thread="" onClick={() => { if (current.threadId) openArtifactSourceThread(current.threadId, artifact.machine); }}>{webT("artifacts.actions.openSourceThread")}</button> : null}
          <button className="artifact-action" type="button" data-artifact-revise="" onClick={revise}>{webT("artifacts.actions.revise")}</button>
          {props.placement === "panel" ? <button className="artifact-action" type="button" onClick={() => openInArtifacts({ artifactId: current.artifactId, machine: artifact.machine, title: current.title, version: shown })}>{webT("artifacts.actions.openStudio")}</button> : null}
          <div className="artifact-menu-separator" role="separator" />
          <button className="artifact-action" type="button" data-artifact-delete="" onClick={() => void confirmRemove()}>{webT("artifacts.actions.delete")}</button>
          </div></details>
          {props.actions}
        </div>
        {/* The view's own controls, one slim row: the HTML width, the source's language and Edit, or what Compare reads. */}
        {tab === "preview" && framed && shown !== null ? <div className="artifact-viewer-toolbar" data-artifact-toolbar="preview">
          <div className="artifact-segmented goat2-segmented" role="radiogroup" aria-label={webT("artifacts.viewer.viewportAria")}>
            {(["desktop", "mobile"] as const).map((option) => (
              <button key={option} type="button" role="radio" aria-checked={viewport === option} className="artifact-segment goat2-segment" data-artifact-viewport-option={option} onClick={() => setViewport(option)}>
                {webT(option === "desktop" ? "artifacts.viewer.viewportDesktop" : "artifacts.viewer.viewportMobile")}
              </button>
            ))}
          </div>
        </div> : null}
        {tab === "code" && !draft && codeText !== null && shown !== null ? <div className="artifact-viewer-toolbar" data-artifact-toolbar="code">
          <span className="artifact-language-pill" data-artifact-code-language="">{language}</span>
          <span className="artifact-toolbar-meta" data-artifact-line-count="">{artifactLineCount(codeText) === 1 ? webT("artifacts.viewer.lineCountOne") : webT("artifacts.viewer.lineCount", { count: artifactLineCount(codeText) })}</span>
          <span className="artifact-header-spacer" />
          <button className="artifact-action artifact-ghost" type="button" data-artifact-edit="" onClick={() => { setDraft({ text: codeText, base: shown }); setConflict(false); }}>{webT("artifacts.actions.edit")}</button>
        </div> : null}
        {tab === "diff" && older.length > 0 ? <div className="artifact-viewer-toolbar" data-artifact-toolbar="diff">
            <label className="artifact-version-picker">
              <span className="artifact-sr-only">{webT("artifacts.viewer.compareAria")}</span>
              <select data-artifact-diff-base="" value={diffBase ?? ""} onChange={(e) => setBase(Number(e.target.value))}>
                {older.map((v) => <option key={v} value={v}>{webT("artifacts.viewer.compareWith", { version: v })}</option>)}
              </select>
            </label>
            {comparesVisually(kind) ? <div className="artifact-segmented goat2-segmented" role="radiogroup" aria-label={webT("artifacts.viewer.compareModeAria")}>
              {(["lines", "visual"] as const).map((mode) => (
                <button key={mode} type="button" role="radio" aria-checked={compareMode === mode} className="artifact-segment goat2-segment" data-artifact-compare-mode={mode} onClick={() => setCompareMode(mode)}>
                  {webT(mode === "lines" ? "artifacts.viewer.compareLines" : "artifacts.viewer.compareVisual")}
                </button>
              ))}
            </div> : null}
        </div> : null}
        {/* An older version: one quiet row says so and offers both ways out (back to the latest, or restore this one). */}
        {shown !== null && shown < latest ? <div className="artifact-viewer-banner" data-artifact-version-banner="">
          <span>{webT("artifacts.actions.viewingVersion", { version: shown, latest })}</span>
          <button className="artifact-action artifact-ghost" type="button" onClick={() => setSelected(null)}>{webT("artifacts.actions.backLatest")}</button>
          <button type="button" className="artifact-restore" data-artifact-restore="" disabled={restoring} onClick={() => void restore()}>
            {webT("artifacts.viewer.restoreAs", { version: latest + 1 })}
          </button>
        </div> : null}
        {/* A newer version arrived while editing; once the body shows the conflict or the latest text, it says so there. */}
        {draft && latest > draft.base && !conflict && latestText === null ? <div className="artifact-viewer-banner" role="status" data-artifact-newer="">
          <span>{webT("artifacts.actions.newVersion", { version: latest })}</span>
          <button className="artifact-action artifact-ghost" type="button" onClick={() => void openLatest()}>{webT("artifacts.actions.openLatest")}</button>
        </div> : null}
        {notice ? <div className="artifact-viewer-notice" role="status" data-artifact-notice="">{notice}</div> : null}
        {workspacePath !== null ? <form className="artifact-delete-confirm" {...imeWorkspaceForm} onSubmit={(e) => { e.preventDefault(); void saveWorkspace(overwrite); }}>
          <label>{webT("artifacts.actions.workspacePath")} <input value={workspacePath} onChange={(e) => { setWorkspacePath(e.target.value); setOverwrite(false); workspaceKey.current = null; }} /></label>
          {overwrite ? <p role="alert">{webT("artifacts.actions.overwriteConfirm")}</p> : null}
          <button type="button" onClick={() => { setWorkspacePath(null); setOverwrite(false); workspaceKey.current = null; }}>{webT("artifacts.actions.cancel")}</button>
          <button type="submit" disabled={busy || !workspacePath.trim()}>{webT(overwrite ? "artifacts.actions.overwrite" : "artifacts.actions.save")}</button>
        </form> : null}
        {!notice && pin?.disabled && pin.reason === "limit" ? (
          <div className="artifact-viewer-notice" data-artifact-pin-limit="">{webT("artifacts.viewer.pinLimit", { max: ARTIFACT_MAX_PINNED_VERSIONS })}</div>
        ) : null}
      </div>
      {/* The panel's focus default (workspaceFocus.ts): opening the artifact focuses its content, never the first control. */}
      <div className="artifact-viewer-body" data-artifact-body={tab} data-artifact-kind={kind} tabIndex={-1} data-workspace-focus-default="">{body}</div>
    </div>
  );
}
