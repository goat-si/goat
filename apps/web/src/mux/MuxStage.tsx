// GOAT View Multiplexer stage (Part 7 P1-26, MUX-2): the main well's single view or the active Space's split panes.
// Drag targets follow the Composer-First Drop Precedence (dropPrecedence.ts): a composer under the pointer wins before any
// split zone, entering it clears the split preview, and a composer drop only inserts. A zoomed pane hides its siblings
// with display: none + inert, never unmounting them, so their scroll, drafts and terminals stay exactly as they were.
import { useEffect, useLayoutEffect, useState, type ReactNode } from "react";
import { adjacentPaneId, MUX_MIN_CHILD_WEIGHT, type MuxNode, type MuxPaneNode, type MuxSplitNode } from "@goat2/client";
import { HintTooltip } from "../HintTooltip.tsx";
import { MUX_THREAD_DROP_EVENT, muxThreadDropTargetProps, useThreadDragPoint } from "../surfaces.ts";
import { LOCAL_HOST_ENVIRONMENT_ID, threadKey as makeThreadKey, threadKeyParts } from "../host/threadIdentity.ts";
import { useWebT } from "../i18n/index.ts";
import { useLatestRef } from "../lib/useLatest.ts";
import { canSplitPane, hitTestZone, stageMaxPanes, zonePreviewRect, type MuxPaneKind, type MuxRect } from "./dropGeometry.ts";
import { dropActionFor, nextDragOverlay, NO_DRAG_OVERLAY, resolveMuxDropTarget, type ComposerDropTarget, type MuxDragOverlay, type MuxDropResolvers, type SplitDropTarget } from "./dropPrecedence.ts";
import { beginMuxDrag, setMuxDropHandler, useMuxDrag, type MuxDragState } from "./muxDrag.ts";
import { PaneActions } from "./PaneActions.tsx";
import { PaneTitle } from "./PaneTitle.tsx";
import { CloseGlyph } from "./muxIcons.tsx";
import { muxShortcutLabel } from "./muxShortcuts.ts";
import { activeSpace, entityOfContent, focusedEntity, spacePanes, type MuxEntity, type MuxSpace } from "./spaces.ts";
import { spacesStore, useSpaces, type SpacesStore } from "./spacesStore.ts";
import { shouldUnzoomForDragHover, ZOOM_DRAG_HOVER_UNZOOM_MS, zoomPill } from "./zoom.ts";
import { narrowStageView, soloPaneId, useStageViewport } from "./narrowStage.ts";
import { PaneSwitcherStrip } from "./PaneSwitcherStrip.tsx";
import { previewShare, shareUnitPx, SplitDivider } from "../split/SplitDivider.tsx";
import "./mux.css";

/** The single view is one pane for the drop geometry. */
export const SINGLE_PANE_ID = "single";
const LOCAL_ENVIRONMENTS = new Set([LOCAL_HOST_ENVIRONMENT_ID, "goat2-local"]);

type TerminalEntity = Extract<MuxEntity, { kind: "terminal" }>;

export interface MuxStageProps {
  /** The single view (today's thread canvas); shown while no Space is active. */
  readonly single: ReactNode;
  /** What the single view shows: the other half of a Space an edge drop creates. */
  readonly singleEntity: MuxEntity | null;
  /** Below 768pt the stage stays single-pane (Spaces are a desktop arrangement). */
  readonly narrow: boolean;
  readonly renderChat: (threadKey: string, paneId: string, hidden: boolean) => ReactNode;
  readonly renderTerminal: (entity: TerminalEntity, paneId: string, hidden: boolean) => ReactNode;
  readonly titleOf: (entity: MuxEntity) => string;
  readonly machineOffline: (entity: MuxEntity) => boolean;
  readonly machineName: (entity: MuxEntity) => string;
  /** The active Space's focused chat changed: the route, header and right panel follow it. */
  readonly onFocusThread: (threadKey: string) => void;
  /** The stage went back to the single view of this entity (center drop, last pane left, dissolve). */
  readonly onShowSingle: (entity: MuxEntity) => void;
  /** Inserts text into a chat's composer (a terminal dropped on it); false when that composer is not on screen. */
  readonly insertIntoComposer: (threadKey: string, text: string) => boolean;
  /** MUX-3: extra header controls of a terminal pane (Needs-you dot, alert mute). */
  readonly terminalHeaderExtras?: (entity: TerminalEntity, paneId: string) => ReactNode;
  /** MUX-3: a sticky rename of a terminal pane (double-click its title); null clears it. */
  readonly onRenameTerminal?: (entity: TerminalEntity, title: string | null) => void;
  /** Renames the thread a chat pane shows (the pane menu's Rename). */
  readonly onRenameChat?: (threadKey: string, title: string) => void;
  /** Opens a terminal right of or below a pane (a terminal pane's own folder, a chat pane's thread). */
  readonly onSplitPane?: (paneId: string, zone: "right" | "bottom") => void;
  /** A pane swapped places from its menu: its content mounts again, so the app gives it the keyboard focus back. */
  readonly onPaneMoved?: (paneId: string) => void;
  readonly platform?: string;
  readonly store?: SpacesStore;
}

interface DragFrame {
  readonly overlay: MuxDragOverlay;
  readonly rect: MuxRect | null;
  /** The hovered composer card's own corners (Appearance has sharp, soft and docked composers). */
  readonly radius?: string | undefined;
}

const NO_FRAME: DragFrame = { overlay: NO_DRAG_OVERLAY, rect: null };

function kindOf(entity: MuxEntity): MuxPaneKind {
  return entity.kind === "terminal" ? "terminal" : "chat";
}

function elementAt(stage: HTMLElement, x: number, y: number): Element | null {
  const doc = stage.ownerDocument;
  if (typeof doc.elementFromPoint !== "function") return null;
  const hit = doc.elementFromPoint(x, y);
  return hit && stage.contains(hit) ? hit : null;
}

function relative(stage: HTMLElement, rect: MuxRect): MuxRect {
  const box = stage.getBoundingClientRect();
  return { left: rect.left - box.left, top: rect.top - box.top, width: rect.width, height: rect.height };
}

/** The DOM resolvers of one stage: a visible composer ([data-chat-composer-drop-target]) or a pane's 5 zones. */
export function stageDropResolvers(stage: HTMLElement, context: {
  readonly previous: SplitDropTarget | null;
  readonly incoming: MuxPaneKind;
  readonly paneCount: number;
  readonly single: boolean;
}): MuxDropResolvers {
  return {
    resolveComposerDropTarget: (x, y): ComposerDropTarget | null => {
      const composer = elementAt(stage, x, y)?.closest<HTMLElement>("[data-chat-composer-drop-target]");
      if (!composer) return null;
      const pane = composer.closest<HTMLElement>("[data-mux-pane-id]");
      return { kind: "composer", paneId: pane && stage.contains(pane) ? pane.dataset.muxPaneId ?? SINGLE_PANE_ID : SINGLE_PANE_ID };
    },
    resolveSplitPaneDropTarget: (x, y): SplitDropTarget | null => {
      const hit = elementAt(stage, x, y);
      if (!hit) return null;
      const paneElement = context.single ? stage : hit.closest<HTMLElement>("[data-mux-pane-id]");
      if (!paneElement || !stage.contains(paneElement)) return null;
      const paneId = context.single ? SINGLE_PANE_ID : paneElement.dataset.muxPaneId ?? SINGLE_PANE_ID;
      const rect = paneElement.getBoundingClientRect();
      const previous = context.previous?.paneId === paneId ? context.previous.zone : null;
      const zone = hitTestZone(rect, x, y, previous);
      if (zone === null) return null;
      const targetKind: MuxPaneKind = paneElement.dataset.muxPaneKind === "terminal" ? "terminal" : "chat";
      const box = stage.getBoundingClientRect();
      const room = zone === "center" || context.paneCount < stageMaxPanes(box.width, box.height);
      return { kind: "split", paneId, zone, allowed: room && canSplitPane(rect, zone, targetKind, context.incoming) };
    },
  };
}

function attrValue(value: string): string {
  return value.replace(/["\\]/g, (char) => "\\" + char);
}

function paneRect(stage: HTMLElement, paneId: string): MuxRect {
  const element = paneId === SINGLE_PANE_ID ? stage : stage.querySelector<HTMLElement>("[data-mux-pane-id=\"" + attrValue(paneId) + "\"]") ?? stage;
  // A plain object: DOMRect's fields are prototype getters, so spreading one (zonePreviewRect) would drop them.
  const { left, top, width, height } = element.getBoundingClientRect();
  return { left, top, width, height };
}

/** A thread drag ref (v1 environment + thread id) as a GOAT 2 thread key. */
export function threadKeyOfRef(ref: { readonly threadId: string; readonly environmentId?: string | undefined }): string {
  const env = ref.environmentId ?? LOCAL_HOST_ENVIRONMENT_ID;
  return LOCAL_ENVIRONMENTS.has(env) ? ref.threadId : makeThreadKey(ref.threadId, { nodeId: env });
}

function refOfThreadKey(key: string, title: string) {
  const parts = threadKeyParts(key);
  return parts ? { threadId: parts.threadId, environmentId: parts.nodeId, title } : { threadId: key, environmentId: LOCAL_HOST_ENVIRONMENT_ID, title };
}

function containsPane(node: MuxNode, paneId: string): boolean {
  return node.type === "pane" ? node.id === paneId : containsPane(node.children[0], paneId) || containsPane(node.children[1], paneId);
}

export function MuxStage(props: MuxStageProps) {
  const t = useWebT();
  const store = props.store ?? spacesStore();
  const { spaces, notice } = useSpaces(store);
  const space = props.narrow ? null : activeSpace(spaces);
  const singleTerminal = space === null && props.singleEntity?.kind === "terminal" ? props.singleEntity : null;
  const [stage, setStage] = useState<HTMLDivElement | null>(null);
  const [frame, setFrame] = useState<DragFrame>(NO_FRAME);
  const frameRef = useLatestRef(frame);
  const latest = useLatestRef({ props, space, store });
  const threadDrag = useThreadDragPoint();
  const muxDrag = useMuxDrag();
  const point = muxDrag ? { x: muxDrag.x, y: muxDrag.y, incoming: kindOf(muxDrag.payload.entity) } : threadDrag ? { x: threadDrag.x, y: threadDrag.y, incoming: "chat" as const } : null;
  const px = point?.x ?? null;
  const py = point?.y ?? null;
  const incoming = point?.incoming ?? "chat";
  const paneCount = space ? spacePanes(space).length : 1;

  const resolveAt = (x: number, y: number, kind: MuxPaneKind, previous: SplitDropTarget | null) => stage === null ? null
    : resolveMuxDropTarget(x, y, stageDropResolvers(stage, { previous, incoming: kind, paneCount, single: space === null }));

  // ratchet-allow react-effect-hooks -- reads the DOM under the drag pointer (elementFromPoint, pane rects) to place the drop preview
  useLayoutEffect(() => {
    if (stage === null || px === null || py === null) {
      setFrame((prev) => (prev === NO_FRAME ? prev : NO_FRAME));
      return;
    }
    const target = resolveMuxDropTarget(px, py, stageDropResolvers(stage, {
      previous: frameRef.current.overlay.pendingSplitDrop, incoming, paneCount, single: space === null,
    }));
    setFrame((prev) => {
      const overlay = nextDragOverlay(prev.overlay, target);
      if (overlay === prev.overlay) return prev;
      if (overlay.dragOverComposerPaneId !== null) {
        const composer = elementAt(stage, px, py)?.closest<HTMLElement>("[data-chat-composer-drop-target]");
        // The ring outlines the composer card (its own drop surface), not the full-width area around it.
        const card = composer?.querySelector<HTMLElement>("[data-thread-context-drop]") ?? composer;
        return { overlay, rect: card ? relative(stage, card.getBoundingClientRect()) : null, radius: card ? getComputedStyle(card).borderRadius : undefined };
      }
      const split = overlay.pendingSplitDrop;
      return { overlay, rect: split ? relative(stage, zonePreviewRect(paneRect(stage, split.paneId), split.zone)) : null };
    });
  }, [stage, px, py, incoming, paneCount, space?.id, space?.layoutTree]);

  const layoutDrop = (entity: MuxEntity, sourcePaneId: string | null, split: SplitDropTarget) => {
    const box = stage?.getBoundingClientRect();
    const current = latest.current;
    const result = current.store.drop({
      entity,
      sourcePaneId,
      zone: split.zone,
      targetPaneId: split.paneId === SINGLE_PANE_ID ? null : split.paneId,
      singleEntity: current.props.singleEntity,
      maxPanes: box ? stageMaxPanes(box.width, box.height) : 1,
    });
    if (result.outcome === "open_single") current.props.onShowSingle(entity);
  };

  const dropOnComposer = (paneId: string, refs: ReadonlyArray<{ readonly threadId: string; readonly environmentId?: string | undefined }>) => {
    const pane = paneId === SINGLE_PANE_ID ? stage : stage?.querySelector("[data-mux-pane-id=\"" + attrValue(paneId) + "\"]");
    const composerTarget = pane?.querySelector("[data-chat-composer-drop-target] [data-thread-context-drop]");
    composerTarget?.dispatchEvent(new CustomEvent(MUX_THREAD_DROP_EVENT, { detail: refs }));
  };

  // v1's pointer thread drag dispatches its drop on the deepest drop target: a composer card handles its own, so the
  // stage hears the rest and acts on what it showed: the ringed composer (released beside its card) or the split preview.
  // ratchet-allow react-effect-hooks -- listens for v1's thread drop CustomEvent on the stage element
  useEffect(() => {
    if (stage === null) return;
    const onDrop = (event: Event) => {
      const refs = (event as CustomEvent<ReadonlyArray<{ threadId: string; environmentId?: string }>>).detail;
      const { dragOverComposerPaneId, pendingSplitDrop: split } = frameRef.current.overlay;
      setFrame(NO_FRAME);
      if (dragOverComposerPaneId !== null) {
        dropOnComposer(dragOverComposerPaneId, refs);
        return;
      }
      const first = refs[0];
      const action = dropActionFor(split);
      if (!first || action.kind !== "layout" || split === null) return;
      layoutDrop({ kind: "chat", threadKey: threadKeyOfRef(first) }, null, split);
    };
    stage.addEventListener(MUX_THREAD_DROP_EVENT, onDrop);
    return () => stage.removeEventListener(MUX_THREAD_DROP_EVENT, onDrop);
  }, [stage]);

  const muxDrop = (state: MuxDragState) => {
    const target = resolveAt(state.x, state.y, kindOf(state.payload.entity), frameRef.current.overlay.pendingSplitDrop);
    setFrame(NO_FRAME);
    const action = dropActionFor(target);
    const { entity, sourcePaneId } = state.payload;
    if (action.kind === "insert") {
      const current = latest.current;
      const paneEntity = action.paneId === SINGLE_PANE_ID ? current.props.singleEntity : current.space
        ? entityOfContent(spacePanes(current.space).find((p) => p.id === action.paneId)?.content ?? { kind: "launcher" })
        : null;
      if (paneEntity?.kind !== "chat") return;
      if (entity.kind === "terminal") {
        current.props.insertIntoComposer(paneEntity.threadKey, t("mux.drop.terminalMention", { label: state.payload.label, cwd: entity.cwd }));
        return;
      }
      dropOnComposer(action.paneId, [refOfThreadKey(entity.threadKey, state.payload.label)]);
      return;
    }
    if (action.kind === "layout" && target?.kind === "split") layoutDrop(entity, sourcePaneId, target);
  };
  const muxDropRef = useLatestRef(muxDrop);
  // ratchet-allow react-effect-hooks -- registers this stage as the target of released multiplexer pointer drags
  useEffect(() => setMuxDropHandler((state) => muxDropRef.current(state)), []);

  // A drag that hovers a zoomed Space for 300ms unzooms it, so every pane's zones can be reached.
  const zoomedPaneId = space?.layoutTree.maximizedPaneId ?? null;
  const hovering = point !== null && frame.overlay !== NO_DRAG_OVERLAY;
  // ratchet-allow react-effect-hooks -- a timer: 300ms of drag hover over a zoomed Space unzooms it
  useEffect(() => {
    if (!hovering || zoomedPaneId === null || space === null) return;
    const started = Date.now();
    const spaceId = space.id;
    const timer = setTimeout(() => {
      if (shouldUnzoomForDragHover(started, Date.now())) latest.current.store.toggleZoom(spaceId, zoomedPaneId);
    }, ZOOM_DRAG_HOVER_UNZOOM_MS);
    return () => clearTimeout(timer);
  }, [hovering, zoomedPaneId, space?.id]);

  // The focused chat of the active Space is the open thread (header, right panel, terminal drawer follow it).
  const focusedChat = space ? focusedEntity(space) : null;
  const focusedThreadKey = focusedChat?.kind === "chat" ? focusedChat.threadKey : null;
  // ratchet-allow react-effect-hooks -- keeps the app's open thread in step with the Space's focused pane
  useEffect(() => {
    if (focusedThreadKey !== null) latest.current.props.onFocusThread(focusedThreadKey);
  }, [focusedThreadKey]);

  // MUX-4: under 880px a Space whose panes no longer fit shows one pane at a time behind the Pane Switcher Strip.
  const viewport = useStageViewport(stage);
  const narrowView = narrowStageView(space?.layoutTree ?? null, viewport);
  const solo = space ? soloPaneId(space.layoutTree, narrowView) : null;
  const strip = space !== null && narrowView?.mode === "strip" ? narrowView : null;

  const room = viewport === null || viewport.width <= 0 || paneCount < stageMaxPanes(viewport.width, viewport.height);

  const overlay = frame.overlay;
  return (
    <div
      ref={setStage}
      className="goat-mux-stage"
      data-mux-stage=""
      data-mux-pane-kind={singleTerminal ? "terminal" : "chat"}
      data-mux-pane-id={singleTerminal ? SINGLE_PANE_ID : undefined}
      data-mux-space={space?.id ?? ""}
      data-mux-strip={strip ? "true" : undefined}
      data-drag-over-composer={overlay.dragOverComposerPaneId ?? undefined}
      data-pending-split={overlay.pendingSplitDrop ? overlay.pendingSplitDrop.paneId + ":" + overlay.pendingSplitDrop.zone : undefined}
      {...muxThreadDropTargetProps()}
      onDragOver={(event) => {
        // Files, images and text: only a composer takes them, so outside one there is no preview at all.
        if (stage === null) return;
        const composer = resolveMuxDropTarget(event.clientX, event.clientY, { ...stageDropResolvers(stage, { previous: null, incoming: "chat", paneCount, single: space === null }), resolveSplitPaneDropTarget: () => null });
        setFrame((prev) => {
          const next = nextDragOverlay(prev.overlay, composer);
          return next === prev.overlay ? prev : { overlay: next, rect: null };
        });
      }}
      onDragLeave={(event) => { if (event.relatedTarget === null || !stage?.contains(event.relatedTarget as Node)) setFrame(NO_FRAME); }}
      onDrop={() => setFrame(NO_FRAME)}
    >
      {singleTerminal ? props.renderTerminal(singleTerminal, SINGLE_PANE_ID, false)
        : space === null ? props.single : <NodeView node={space.layoutTree.root} space={space} stage={props} store={store} hidden={false} solo={solo} room={room} />}
      {strip !== null && space !== null ? (
        <PaneSwitcherStrip view={strip} onShow={(paneId) => store.focusPane(space.id, paneId)} titleOf={(paneId) => {
          const entity = entityOfContent(spacePanes(space).find((pane) => pane.id === paneId)?.content ?? { kind: "launcher" });
          return entity ? props.titleOf(entity) : t("mux.pane.missing");
        }} />
      ) : null}
      {frame.rect !== null && overlay.pendingSplitDrop !== null ? (
        <div className="goat-mux-drop-preview" data-mux-drop-preview={overlay.pendingSplitDrop.zone} data-allowed={overlay.pendingSplitDrop.allowed ? "true" : "false"}
          aria-label={overlay.pendingSplitDrop.allowed ? undefined : t("mux.drop.refused")}
          style={{ left: frame.rect.left, top: frame.rect.top, width: frame.rect.width, height: frame.rect.height }} />
      ) : null}
      {frame.rect !== null && overlay.dragOverComposerPaneId !== null ? (
        <div className="goat-mux-composer-ring" data-mux-composer-ring="" style={{ left: frame.rect.left, top: frame.rect.top, width: frame.rect.width, height: frame.rect.height, borderRadius: frame.radius }} />
      ) : null}
      <SpacesNotice store={store} notice={notice} onShowSingle={props.onShowSingle} />
    </div>
  );
}

function SpacesNotice({ store, notice, onShowSingle }: {
  readonly store: SpacesStore;
  readonly notice: ReturnType<SpacesStore["getSnapshot"]>["notice"];
  readonly onShowSingle: (entity: MuxEntity) => void;
}) {
  const t = useWebT();
  if (notice === null) return null;
  if (notice.kind === "undo") {
    return (
      <div className="goat-mux-notice" role="status" data-mux-notice="undo">
        <span>{notice.count === 1 ? t("mux.spaces.dissolved") : t("mux.spaces.dissolvedAll", { count: notice.count })}</span>
        <button type="button" className="goat-mux-ghost" onClick={() => store.undo()}>{t("mux.spaces.undo")}</button>
        <button type="button" className="goat2-pane-btn" aria-label={t("mux.spaces.dismiss")} onClick={() => store.dismissNotice()}><CloseGlyph /></button>
      </div>
    );
  }
  return (
    <div className="goat-mux-notice" role="alert" data-mux-notice="cap">
      <span>{t("mux.spaces.cap")}</span>
      <button type="button" className="goat-mux-ghost" data-mux-dissolve-oldest="" onClick={() => {
        const result = store.dissolveOldestAndDrop();
        if (result?.outcome === "open_single") onShowSingle(notice.request.entity);
      }}>{t("mux.spaces.capAction")}</button>
      <button type="button" className="goat2-pane-btn" aria-label={t("mux.spaces.dismiss")} onClick={() => store.dismissNotice()}><CloseGlyph /></button>
    </div>
  );
}

interface NodeViewProps {
  readonly node: MuxNode;
  readonly space: MuxSpace;
  readonly stage: MuxStageProps;
  readonly store: SpacesStore;
  /** An ancestor is hidden by the zoom. */
  readonly hidden: boolean;
  /** The one pane shown (zoomed, or the narrow strip's pane); null shows every pane. */
  readonly solo: string | null;
  /** The stage fits one more pane. */
  readonly room: boolean;
}

/** Same element tree whether or not a pane is zoomed: the zoom only changes display and inert (zero unmount). */
function NodeView({ node, space, stage, store, hidden, solo, room }: NodeViewProps) {
  if (node.type === "pane") return <PaneView pane={node} space={space} stage={stage} store={store} hidden={hidden || (solo !== null && solo !== node.id)} solo={solo} room={room} />;
  return <SplitView split={node} space={space} stage={stage} store={store} hidden={hidden} solo={solo} room={room} />;
}

function SplitView({ split, space, stage, store, hidden, solo, room }: Omit<NodeViewProps, "node"> & { readonly split: MuxSplitNode }) {
  const zoomed = solo;
  const [first, second] = split.children;
  const showFirst = zoomed === null || containsPane(first, zoomed);
  const showSecond = zoomed === null || containsPane(second, zoomed);
  const both = showFirst && showSecond;
  const cell = (show: boolean, weight: number) => ({ display: show ? "flex" : "none", flexGrow: both ? weight : 1 });
  return (
    <div className="goat-mux-split" data-mux-split={split.id} data-direction={split.direction}>
      <div className="goat-mux-cell" style={cell(showFirst, split.weights[0])} inert={!showFirst || undefined}>
        <NodeView node={first} space={space} stage={stage} store={store} hidden={hidden || !showFirst} solo={solo} room={room} />
      </div>
      <Divider split={split} spaceId={space.id} store={store} hidden={!both} />
      <div className="goat-mux-cell" style={cell(showSecond, split.weights[1])} inert={!showSecond || undefined}>
        <NodeView node={second} space={space} stage={stage} store={store} hidden={hidden || !showSecond} solo={solo} room={room} />
      </div>
    </div>
  );
}

function Divider({ split, spaceId, store, hidden }: { readonly split: MuxSplitNode; readonly spaceId: string; readonly store: SpacesStore; readonly hidden: boolean }) {
  const t = useWebT();
  return (
    <SplitDivider
      line={split.direction === "horizontal" ? "vertical" : "horizontal"}
      label={t("mux.pane.divider")}
      value={split.weights[0]}
      valueText={Math.round(split.weights[0]) + "%"}
      min={MUX_MIN_CHILD_WEIGHT}
      max={100 - MUX_MIN_CHILD_WEIGHT}
      unitPx={shareUnitPx}
      step={2}
      largeStep={10}
      hidden={hidden}
      onPreview={previewShare}
      onCommit={(share) => store.setSplitWeights(spaceId, split.id, [share, 100 - share])}
      onEqualize={() => store.setSplitWeights(spaceId, split.id, [50, 50])}
      data={{ "data-mux-divider": split.id }}
    />
  );
}

function PaneView({ pane, space, stage, store, hidden, room }: Omit<NodeViewProps, "node"> & { readonly pane: MuxPaneNode }) {
  const t = useWebT();
  const [renaming, setRenaming] = useState(false);
  const entity = entityOfContent(pane.content);
  const { layoutTree } = space;
  const focused = layoutTree.focusedPaneId === pane.id;
  const zoomed = layoutTree.maximizedPaneId === pane.id;
  const pill = zoomed ? zoomPill(layoutTree) : null;
  const platform = stage.platform ?? platformOf();
  const title = entity ? stage.titleOf(entity) : t("mux.pane.missing");
  const offline = entity !== null && stage.machineOffline(entity);
  const focus = () => { if (!focused) store.focusPane(space.id, pane.id); };
  const detach = () => {
    const result = store.detach(space.id, pane.id);
    if (result.dissolvedTo) stage.onShowSingle(result.dissolvedTo);
  };
  const rename = entity?.kind === "terminal" ? stage.onRenameTerminal && ((value: string | null) => stage.onRenameTerminal?.(entity, value))
    : entity?.kind === "chat" ? stage.onRenameChat && ((value: string | null) => { if (value !== null && value !== title) stage.onRenameChat?.(entity.threadKey, value); })
    : undefined;
  const body = entity === null
    ? <div className="goat-mux-placeholder">{t("mux.pane.missing")}</div>
    : entity.kind === "terminal"
      ? stage.renderTerminal(entity, pane.id, hidden)
      : offline
        ? <div className="goat-mux-placeholder" data-mux-offline=""><strong>{t("mux.pane.offline", { machine: stage.machineName(entity) })}</strong><span>{t("mux.pane.offlineBody")}</span></div>
        : <div className="goat-mux-chat" data-split-thread-pane="">{stage.renderChat(entity.threadKey, pane.id, hidden)}</div>;
  return (
    <section
      className="goat-mux-pane"
      data-mux-pane-id={pane.id}
      data-mux-pane-kind={entity?.kind === "terminal" ? "terminal" : "chat"}
      data-focused={focused ? "true" : "false"}
      aria-label={title}
      inert={hidden || undefined}
      style={hidden ? { display: "none" } : undefined}
      onPointerDownCapture={focus}
      onFocusCapture={(event) => {
        // Tab from one pane into the next moves the focus mark. A composer that focuses itself while a Space opens does not.
        const from = event.relatedTarget;
        if (from instanceof Element && from.closest("[data-mux-stage]") !== null) focus();
      }}
    >
      <header
        className="goat-mux-pane-header"
        onPointerDown={(event) => {
          const target = event.target as Element;
          // The pane menu is a portal: its events bubble here through React without being inside the header.
          if (entity === null || !event.currentTarget.contains(target) || target.closest("button, input")) return;
          beginMuxDrag(event.nativeEvent, { entity, sourcePaneId: pane.id, label: title });
        }}
      >
        <span className="goat2-pane-dot" data-on={focused ? "true" : "false"} aria-hidden="true" />
        <PaneTitle title={title} onRename={rename} editing={{ on: renaming, set: setRenaming, pencil: entity?.kind === "terminal" }}
          inputLabel={entity?.kind === "chat" ? t("mux.pane.renameInput") : undefined} />
        {entity?.kind === "terminal" ? stage.terminalHeaderExtras?.(entity, pane.id) : null}
        {pill ? (
          <HintTooltip label={t("mux.pane.unzoom", { shortcut: muxShortcutLabel("zoom", platform) })} side="bottom">
            <button type="button" className="goat-mux-zoom-pill" data-mux-zoom-pill="" aria-label={t("mux.pane.zoomed", { index: pill.index, total: pill.total, shortcut: muxShortcutLabel("zoom", platform) })}
              onClick={() => store.toggleZoom(space.id, pane.id)}>{t("mux.strip.count", { index: pill.index, total: pill.total })}</button>
          </HintTooltip>
        ) : null}
        <PaneActions
          platform={platform}
          kind={entity?.kind === "terminal" ? "terminal" : "chat"}
          quiet={!focused}
          zoomed={zoomed}
          room={room}
          onSplit={entity !== null && stage.onSplitPane ? (zone) => stage.onSplitPane?.(pane.id, zone) : null}
          onZoom={() => store.toggleZoom(space.id, pane.id)}
          canSwap={(direction) => adjacentPaneId(layoutTree, pane.id, direction) !== null}
          onSwap={(direction) => {
            const other = adjacentPaneId(layoutTree, pane.id, direction);
            if (other === null) return;
            store.swapPanes(space.id, pane.id, other);
            stage.onPaneMoved?.(pane.id);
          }}
          onEqualize={() => store.equalize(space.id)}
          onRename={rename ? () => setRenaming(true) : null}
          onDissolve={() => {
            const result = store.dissolve(space.id);
            if (result.singleEntity) stage.onShowSingle(result.singleEntity);
          }}
          onClose={detach}
        />
      </header>
      <div className="goat-mux-pane-body">{body}</div>
    </section>
  );
}

export function platformOf(): string {
  return typeof navigator === "undefined" ? "" : navigator.platform;
}

