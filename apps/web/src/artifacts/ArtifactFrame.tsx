import { useLatestRef } from "../lib/useLatest.ts";
// GOAT Artifacts P1-D: one artifact version in a frame (docs/design/artifacts-p1d.md section 3). The frame loads the
// host's render route (/api/artifacts/render/{token}/index.html, P1-C): an opaque-origin, network-less document under
// the Visualize sandbox CSP whose frame-ancestors names this shell's exact origin. BrowserDocumentFrame stays as it is;
// this component owns the artifact-only parts:
//  - every render open is a new frame generation; the storage bridge handle stays with the shell (never the frame),
//  - each frame's first document sends its own MessageChannel port with its hello; only the iframe's first hello is
//    taken (a document it navigates to never gets the bridge), and its second load closes the port for good,
//  - a new version opens in a hidden frame and crossfades in once it has loaded, so the old one never blanks.
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import {
  ARTIFACT_IFRAME_PERMISSIONS_POLICY,
  scheduleDoubleRafReveal,
} from "@goat2/client";
import { injectSandboxEgressLockdown } from "@goat2/client/sandbox-lockdown";
import type { ArtifactRender } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { hostHttpBase } from "../host/hostHttpBase.ts";
import { openArtifactRender, type ArtifactRef } from "./api.ts";
import "./artifacts.css";
import type { ArtifactAiSession } from "./ai/aiSession.ts";
import { ArtifactMachineOffline, isMachineOfflineReason } from "./ArtifactMachineOffline.tsx";
import type { ZoomDirection } from "./artifactZoom.ts";
import { hostedHttp, isHostedWeb, type HostedHttp } from "../hosted/hostedHttp.ts";
import { webT } from "../i18n/index.ts";

const STORAGE_OPS = new Set(["get", "set", "delete", "keys"]);
/** How long a replaced frame stays under the new one while that one fades in. */
export const ARTIFACT_CROSSFADE_MS = 140;

export interface BridgeMessage {
  readonly type: "goat.storage";
  readonly id: number;
  readonly op: string;
  readonly args: Record<string, unknown>;
}

/** A frame's storage call as the bootstrap sends it on its port; null for anything else. */
export function readBridgeMessage(data: unknown): BridgeMessage | null {
  if (!data || typeof data !== "object") return null;
  const m = data as Record<string, unknown>;
  if (m.type !== "goat.storage" || typeof m.id !== "number" || !Number.isSafeInteger(m.id)) return null;
  if (typeof m.op !== "string" || !STORAGE_OPS.has(m.op)) return null;
  const args = m.args && typeof m.args === "object" ? (m.args as Record<string, unknown>) : {};
  return { type: "goat.storage", id: m.id, op: m.op, args };
}

/** The storage route's body for one call: only the fields the route reads, with the frame's generation. */
export function storageRequestBody(message: BridgeMessage, frameGeneration: number): Record<string, unknown> {
  const body: Record<string, unknown> = { frameGeneration };
  if (message.op !== "keys" && typeof message.args.key === "string") body.key = message.args.key;
  if (message.op === "set" && typeof message.args.value === "string") body.value = message.args.value;
  return body;
}

export interface StorageReply {
  readonly ok: boolean;
  readonly value?: unknown;
  readonly code?: string;
}

/** Sends one storage call to the host with the handle; never throws. */
export async function forwardStorageCall(fetcher: typeof fetch, base: string | null, handle: string, frameGeneration: number, message: BridgeMessage): Promise<StorageReply> {
  if (!base) return { ok: false, code: "storage_unavailable" };
  try {
    const response = await fetcher(base + "/api/artifacts/storage/" + message.op, {
      method: "POST",
      headers: { "content-type": "application/json", authorization: "Bearer " + handle },
      body: JSON.stringify(storageRequestBody(message, frameGeneration)),
      credentials: "omit",
      cache: "no-store",
    });
    const json = (await response.json().catch(() => null)) as Record<string, unknown> | null;
    if (!response.ok) return { ok: false, code: typeof json?.code === "string" ? json.code : "storage_failed" };
    return { ok: true, value: json?.value ?? null };
  } catch {
    return { ok: false, code: "storage_failed" };
  }
}

/** The render URL as a frame src: resolved against the host's HTTP origin, http(s) only. */
export function resolveRenderUrl(renderUrl: string, base: string | null): string | null {
  try {
    const resolved = new URL(renderUrl, base ?? (typeof window !== "undefined" ? window.location.href : "http://127.0.0.1/"));
    return resolved.protocol === "http:" || resolved.protocol === "https:" ? resolved.toString() : null;
  } catch {
    return null;
  }
}

/** ART-UX: the hosted web's frame page (public/artifact-shell.html, served with the render route's CSP, sandbox and
 * Permissions-Policy and frame-ancestors 'self'): it takes one document from this window and writes it into itself. */
export const ARTIFACT_SHELL_PATH = "/artifact-shell.html";

/** Reads a render's document from the host through the hosted web's Pen session (no URL of it ever reaches a frame). */
export async function readHostedRender(http: HostedHttp, render: ArtifactRender): Promise<string> {
  const response = await http.fetch(http.base + render.renderUrl, { method: "GET", cache: "no-store", credentials: "omit" });
  const type = response.headers.get("content-type") ?? "";
  if (!response.ok || !/^text\/html\b/i.test(type)) throw new Error(webT("appError.artifactOpenStatus", { status: response.status }));
  return await response.text();
}

/**
 * ART-UX: hands one render's document to the hosted frame page in this iframe. The page says it is ready once (from the
 * iframe's own window, sandboxed origin "null"); only then, and only once, the document goes to it. A message from any
 * other window, or a second ready, gets nothing. With onZoom, the zoom chords the document leaves unhandled come back
 * through it (attachFrameZoom). Returns the cleanup.
 */
export function attachHostedDocument(iframe: HTMLIFrameElement, document: Promise<string>, onError: (message: string) => void, onZoom?: (direction: ZoomDirection) => void): () => void {
  let delivered = false;
  let live = true;
  const detachZoom = onZoom ? attachFrameZoom(iframe, HOSTED_DOCUMENT_LOADS, onZoom) : null;
  const onMessage = (event: MessageEvent) => {
    if (delivered || event.source !== iframe.contentWindow || event.origin !== "null") return;
    const data = event.data as { readonly type?: unknown } | null;
    if (!data || data.type !== "goat.artifact.shell.ready") return;
    delivered = true;
    document.then(
      (html) => {
        if (live) {
          const hardened = injectSandboxEgressLockdown(html);
          iframe.contentWindow?.postMessage(
            { type: "goat.artifact.document", html: onZoom ? withFrameZoomKeys(hardened) : hardened },
            "*",
          );
        }
      },
      (error: unknown) => { if (live) onError(error instanceof Error ? error.message : String(error)); },
    );
  };
  window.addEventListener("message", onMessage);
  return () => {
    live = false;
    detachZoom?.();
    window.removeEventListener("message", onMessage);
  };
}

/**
 * Wires one iframe to the shell for its lifetime. The frame's bootstrap (P1-C storage_bootstrap) runs before any of the
 * artifact's own script and sends a MessageChannel port it made with its hello, so the port belongs to that document:
 * a document the frame navigates to later cannot reach it. Messages from one frame arrive in order, so the first hello
 * from this iframe's window (sandboxed origin "null") is always its first document's; the shell takes only that one
 * and ignores every later hello. The iframe's second load closes the port. Storage calls on the port go to the host
 * with the handle and frame generation, and model calls to `ai` (ai/aiSession.ts), which a person allows and stops; the
 * handle never reaches the frame. Returns the cleanup.
 */
export function attachArtifactBridge(iframe: HTMLIFrameElement, render: ArtifactRender, base: string | null, fetcher: typeof fetch, documentLoads = 1, ai: ArtifactAiSession | null = null): () => void {
  let port: MessagePort | null = null;
  let loads = 0;
  let decided = false;
  const close = () => {
    decided = true;
    port?.close();
    port = null;
  };
  const onLoad = () => {
    loads += 1;
    // The frame's own document is its first load (the route), or its second on the hosted web (the frame page, then
    // the document it wrote); any later load is a navigation and ends the bridge.
    if (loads > documentLoads) close();
  };
  const onMessage = (event: MessageEvent) => {
    if (decided) return;
    if (event.source !== iframe.contentWindow || event.origin !== "null") return;
    const data = event.data as { readonly type?: unknown } | null;
    if (!data || data.type !== "goat.bridge.hello") return;
    decided = true;
    const own = event.ports[0];
    // The first hello decides: one without a port, or for a render without the capability, gets nothing.
    const storage = render.capabilities.storage === true;
    if (!own || !render.bridgeHandle || (!storage && ai === null)) { own?.close(); return; }
    const handle = render.bridgeHandle;
    port = own;
    own.onmessage = (portEvent) => {
      const call = ai?.read(portEvent.data);
      if (ai && call) {
        void ai.call(call).then((reply) => { if (port === own) own.postMessage({ id: call.id, ...reply }); });
        return;
      }
      const message = storage ? readBridgeMessage(portEvent.data) : null;
      if (!message) return;
      void forwardStorageCall(fetcher, base, handle, render.frameGeneration, message).then((reply) => {
        if (port === own) own.postMessage({ id: message.id, ...reply });
      });
    };
  };
  iframe.addEventListener("load", onLoad);
  window.addEventListener("message", onMessage);
  return () => {
    iframe.removeEventListener("load", onLoad);
    window.removeEventListener("message", onMessage);
    close();
  };
}

const FRAME_ZOOM_TYPE = "goat.artifact.zoom";
/** Put into a document the hosted web hands to its frame page: a zoom chord the artifact left unhandled is reported to
 * the viewer, as a web page's is on the desktop. The chords are ui-state/panelZoom.ts zoomChord's. */
const FRAME_ZOOM_SCRIPT = '<script>(function(){var up=window.parent,mac=/mac|iphone|ipad|ipod/i.test(navigator.platform);window.addEventListener("keydown",function(e){if(e.defaultPrevented||!e.isTrusted||e.altKey||e.isComposing||(mac?!e.metaKey||e.ctrlKey:!e.ctrlKey||e.metaKey))return;var d=e.key==="="||e.key==="+"?"in":e.key==="-"?"out":e.key==="0"||(e.code==="Digit0"&&!e.shiftKey)?"reset":null;if(!d)return;e.preventDefault();up.postMessage({type:"goat.artifact.zoom",direction:d},"*");});})();</script>';

/** The script goes right behind the egress lockdown, which stays the document's first script. */
function withFrameZoomKeys(hardened: string): string {
  const end = hardened.indexOf("</script>");
  return end === -1 ? hardened : hardened.slice(0, end + 9) + FRAME_ZOOM_SCRIPT + hardened.slice(end + 9);
}

/**
 * Hears the zoom chords of the document this iframe was opened with. An artifact can send the message by itself, so it is
 * only a request about its own tab: it counts while the frame is shown and holds the focus, never after a navigation.
 */
function attachFrameZoom(iframe: HTMLIFrameElement, documentLoads: number, onZoom: (direction: ZoomDirection) => void): () => void {
  let loads = 0;
  const onLoad = () => { loads += 1; };
  const onMessage = (event: MessageEvent) => {
    if (event.source !== iframe.contentWindow || event.origin !== "null" || loads > documentLoads) return;
    const data = event.data as { readonly type?: unknown; readonly direction?: unknown } | null;
    if (!data || data.type !== FRAME_ZOOM_TYPE || iframe.dataset.shown !== "true" || document.activeElement !== iframe) return;
    if (data.direction === "in" || data.direction === "out" || data.direction === "reset") onZoom(data.direction);
  };
  iframe.addEventListener("load", onLoad);
  window.addEventListener("message", onMessage);
  return () => {
    iframe.removeEventListener("load", onLoad);
    window.removeEventListener("message", onMessage);
  };
}

interface FrameSlot {
  readonly key: number;
  readonly render: ArtifactRender;
  readonly src: string;
  /** The hosted web: the document comes through the Pen session into the frame page (ARTIFACT_SHELL_PATH). */
  readonly hosted: HostedHttp | null;
  /** The ai bridge (ai/index.ts), loaded before a frame that was granted it. */
  readonly ai: typeof import("./ai/index.ts") | null;
}

/** Loads a hosted frame page counts: the page itself, then the document it wrote (artifactShell.browser.test.ts). */
export const HOSTED_DOCUMENT_LOADS = 2;

function BridgedFrame(props: { readonly slot: FrameSlot; readonly title: string; readonly shown: boolean; readonly onLoaded: (key: number) => void; readonly onAi: (key: number, ai: ArtifactAiSession | null) => void; readonly onZoom: (direction: ZoomDirection) => void; readonly onError: (message: string) => void }) {
  const ref = useRef<HTMLIFrameElement>(null);
  const onLoadedRef = useLatestRef(props.onLoaded);
  const onErrorRef = useLatestRef(props.onError);
  const onAiRef = useLatestRef(props.onAi);
  const onZoomRef = useLatestRef(props.onZoom);
  const { slot } = props;
  // oxlint-disable-next-line goat/react-effect-budget -- Attaches this iframe's MessageChannel bridge before its document can say hello (layout phase), for the iframe's lifetime.
  useLayoutEffect(() => {
    const iframe = ref.current;
    if (!iframe) return;
    const hosted = slot.hosted;
    const base = hosted ? hosted.base : hostHttpBase();
    const fetcher = hosted ? hosted.fetch : fetch.bind(globalThis);
    const ai = slot.ai ? new slot.ai.ArtifactAiSession(fetcher, base, slot.render) : null;
    const detach = attachArtifactBridge(iframe, slot.render, base, fetcher, hosted ? HOSTED_DOCUMENT_LOADS : 1, ai);
    if (ai) { onAiRef.current(slot.key, ai); void ai.refresh(); }
    const detachDocument = hosted
      ? attachHostedDocument(iframe, readHostedRender(hosted, slot.render), (message) => onErrorRef.current(message), (direction) => onZoomRef.current(direction))
      : null;
    // The frame is shown once its document has loaded and settled across two animation frames:
    // the route's first load, or on the hosted web the document the frame page wrote (its second load),
    // so a new version never flashes blank or unstyled before first paint.
    let loads = 0;
    let cancelReveal: (() => void) | null = null;
    const loaded = () => {
      loads += 1;
      if (loads === (hosted ? HOSTED_DOCUMENT_LOADS : 1)) {
        cancelReveal?.();
        cancelReveal = scheduleDoubleRafReveal(() => onLoadedRef.current(slot.key));
      }
    };
    iframe.addEventListener("load", loaded);
    return () => {
      cancelReveal?.();
      iframe.removeEventListener("load", loaded);
      detachDocument?.();
      detach();
      if (ai) { ai.close(); onAiRef.current(slot.key, null); }
    };
  }, [slot]);
  return (
    <iframe
      ref={ref}
      className="artifact-frame"
      data-artifact-frame=""
      data-frame-generation={slot.render.frameGeneration}
      data-artifact-version={slot.render.version}
      data-shown={props.shown ? "true" : "false"}
      aria-hidden={props.shown ? undefined : true}
      tabIndex={props.shown ? undefined : -1}
      title={props.title}
      sandbox="allow-scripts allow-forms"
      allow={ARTIFACT_IFRAME_PERMISSIONS_POLICY}
      referrerPolicy="no-referrer"
      src={slot.src}
    />
  );
}

export interface ArtifactFrameProps {
  readonly client: HostClient;
  readonly artifact: ArtifactRef;
  readonly version: number;
  readonly title: string;
  /** The artifact declared the storage capability: ask for the bridge. */
  readonly storage: boolean;
  /** The artifact declared the ai capability, and the host serves it: ask for that bridge too. */
  readonly ai?: boolean;
  /** Shown when the owning machine is another one and out of reach (default: that it is offline). */
  readonly machineOffline?: ReactNode;
  /** A zoom chord pressed inside the frame (hosted web; the desktop's View menu asks panelZoom.ts instead). */
  readonly onZoom?: ((direction: ZoomDirection) => void) | undefined;
}

const loadAiBridge = () => import("./ai/index.ts").catch(() => null);

type AiSessions = Readonly<Record<number, ArtifactAiSession>>;
function withSession(sessions: AiSessions, key: number, session: ArtifactAiSession | null): AiSessions {
  const others = Object.fromEntries(Object.entries(sessions).filter(([held]) => held !== String(key)));
  return session ? { ...others, [key]: session } : others;
}

export function ArtifactFrame(props: ArtifactFrameProps) {
  const { client, artifact, version, storage, ai = false } = props;
  const [sessions, setSessions] = useState<AiSessions>({});
  const [frames, setFrames] = useState<readonly FrameSlot[]>([]);
  const [visibleKey, setVisibleKey] = useState<number | null>(null);
  const [error, setError] = useState<{ readonly message: string; readonly offline: boolean } | null>(null);
  const keyRef = useRef(0);
  const crossfadeTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const visibleKeyRef = useLatestRef(visibleKey);
  const artifactId = artifact.artifactId;
  const machine = artifact.machine;
  const machineKey = machine?.nodeId ?? "";
  // machine is named by machineKey: a new object for the same machine opens nothing new, so the effect reads it here.
  const machineRef = useLatestRef(machine);

  // oxlint-disable-next-line goat/react-effect-budget -- Opens a render (a new frame generation) for each artifact version shown; the host answers asynchronously.
  useEffect(() => {
    let cancelled = false;
    const target = machineRef.current;
    setError(null);
    void openArtifactRender(client, { artifactId, machine: target }, version, storage, ai).then(async (answer) => {
      // Before the frame, which may call at once. Without its chunk the page's calls find no bridge.
      const bridge = answer.ok && answer.value.capabilities.ai === true ? await loadAiBridge() : null;
      if (cancelled) return;
      if (!answer.ok) { setError({ message: answer.message, offline: (target !== null || isHostedWeb()) && isMachineOfflineReason(answer.reason) }); return; }
      // The hosted web reads the document through its Pen session into its own frame page; elsewhere the frame loads the
      // host's render route.
      const hosted = isHostedWeb() ? hostedHttp() : null;
      if (isHostedWeb() && hosted === null) { setError({ message: webT("appError.machineDisconnected"), offline: true }); return; }
      const src = hosted ? ARTIFACT_SHELL_PATH : resolveRenderUrl(answer.value.renderUrl, hostHttpBase());
      if (!src) { setError({ message: webT("appError.artifactOpen"), offline: false }); return; }
      keyRef.current += 1;
      const slot: FrameSlot = { key: keyRef.current, render: answer.value, src, hosted, ai: bridge };
      // At most the shown frame and the one fading in: an older pending frame is dropped (its port closes with it).
      setFrames((current) => [...current.filter((f) => f.key === visibleKeyRef.current), slot]);
    });
    return () => { cancelled = true; };
  }, [client, artifactId, machineKey, version, storage, ai, machineRef, visibleKeyRef]);

  // oxlint-disable-next-line goat/react-effect-budget -- Clears any pending crossfade prune timer when ArtifactFrame unmounts.
  useEffect(() => {
    return () => {
      if (crossfadeTimerRef.current !== null) clearTimeout(crossfadeTimerRef.current);
    };
  }, []);

  const onLoaded = (key: number) => {
    setVisibleKey(key);
    // The old frame stays under the new one until it has faded in, then goes (and its bridge with it).
    if (crossfadeTimerRef.current !== null) clearTimeout(crossfadeTimerRef.current);
    crossfadeTimerRef.current = setTimeout(() => {
      crossfadeTimerRef.current = null;
      setFrames((current) => current.filter((f) => f.key >= key));
    }, ARTIFACT_CROSSFADE_MS);
  };

  if (error && frames.length === 0) {
    if (error.offline) return props.machineOffline ?? <ArtifactMachineOffline machineLabel={machine?.name ?? machineKey} />;
    return <div className="artifact-frame-empty" data-artifact-frame-error="" role="status">{error.message}</div>;
  }
  const onAi = (key: number, session: ArtifactAiSession | null) => setSessions((current) => withSession(current, key, session));
  const shownAi = visibleKey === null ? undefined : sessions[visibleKey];
  const AiBar = frames.find((slot) => slot.key === visibleKey)?.ai?.ArtifactAiBar;
  return (
    <>
    {shownAi && AiBar ? <AiBar key={visibleKey} session={shownAi} /> : null}
    <div className="artifact-frame-stack" data-artifact-frame-stack="">
      {frames.map((slot) => (
        <BridgedFrame key={slot.key} slot={slot} title={props.title} shown={slot.key === visibleKey} onLoaded={onLoaded} onAi={onAi} onZoom={(direction) => props.onZoom?.(direction)}
          onError={(message) => { setFrames((current) => current.filter((f) => f.key !== slot.key)); setError({ message, offline: false }); }} />
      ))}
      {error ? <div className="artifact-frame-notice" role="status">{error.message}</div> : null}
    </div>
    </>
  );
}
