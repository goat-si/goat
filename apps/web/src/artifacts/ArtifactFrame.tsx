// GOAT Artifacts P1-D: one artifact version in a frame (docs/design/artifacts-p1d.md section 3). The frame loads the
// host's render route (/api/artifacts/render/{token}/index.html, P1-C): an opaque-origin, network-less document under
// the Visualize sandbox CSP whose frame-ancestors names this shell's exact origin. BrowserDocumentFrame stays as it is;
// this component owns the artifact-only parts:
//  - every render open is a new frame generation; the storage bridge handle stays with the shell (never the frame),
//  - each frame's first document sends its own MessageChannel port with its hello; only the iframe's first hello is
//    taken (a document it navigates to never gets the bridge), and its second load closes the port for good,
//  - a new version opens in a hidden frame and crossfades in once it has loaded, so the old one never blanks.
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { ArtifactRender } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { hostHttpBase } from "../host/hostHttpBase.ts";
import { openArtifactRender, type ArtifactRef } from "./api.ts";
import "./artifacts.css";
import { ArtifactMachineOffline, isMachineOfflineReason } from "./ArtifactMachineOffline.tsx";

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

/**
 * Wires one iframe to the shell for its lifetime. The frame's bootstrap (P1-C storage_bootstrap) runs before any of the
 * artifact's own script and sends a MessageChannel port it made with its hello, so the port belongs to that document:
 * a document the frame navigates to later cannot reach it. Messages from one frame arrive in order, so the first hello
 * from this iframe's window (sandboxed origin "null") is always its first document's; the shell takes only that one
 * and ignores every later hello. The iframe's second load closes the port. Storage calls on the port go to the host
 * with the handle and frame generation; the handle never reaches the frame. Returns the cleanup.
 */
export function attachArtifactBridge(iframe: HTMLIFrameElement, render: ArtifactRender, base: string | null, fetcher: typeof fetch): () => void {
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
    if (loads > 1) close();
  };
  const onMessage = (event: MessageEvent) => {
    if (decided) return;
    if (event.source !== iframe.contentWindow || event.origin !== "null") return;
    const data = event.data as { readonly type?: unknown } | null;
    if (!data || data.type !== "goat.bridge.hello") return;
    decided = true;
    const own = event.ports[0];
    // The first hello decides: one without a port, or for a render without the capability, gets nothing.
    if (!own || !render.bridgeHandle || render.capabilities.storage !== true) { own?.close(); return; }
    const handle = render.bridgeHandle;
    port = own;
    own.onmessage = (portEvent) => {
      const message = readBridgeMessage(portEvent.data);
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

interface FrameSlot {
  readonly key: number;
  readonly render: ArtifactRender;
  readonly src: string;
}

function BridgedFrame(props: { readonly slot: FrameSlot; readonly title: string; readonly shown: boolean; readonly onLoaded: (key: number) => void }) {
  const ref = useRef<HTMLIFrameElement>(null);
  const onLoadedRef = useRef(props.onLoaded);
  onLoadedRef.current = props.onLoaded;
  const { slot } = props;
  // oxlint-disable-next-line goat/react-effect-budget -- Attaches this iframe's MessageChannel bridge before its document can say hello (layout phase), for the iframe's lifetime.
  useLayoutEffect(() => {
    const iframe = ref.current;
    if (!iframe) return;
    const detach = attachArtifactBridge(iframe, slot.render, hostHttpBase(), fetch.bind(globalThis));
    const loaded = () => onLoadedRef.current(slot.key);
    iframe.addEventListener("load", loaded, { once: true });
    return () => {
      iframe.removeEventListener("load", loaded);
      detach();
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
  /** The owning machine's name when it is another machine: a render it cannot reach shows it offline. */
  readonly machineLabel?: string | null;
}

export function ArtifactFrame(props: ArtifactFrameProps) {
  const { client, artifact, version, storage } = props;
  const [frames, setFrames] = useState<readonly FrameSlot[]>([]);
  const [visibleKey, setVisibleKey] = useState<number | null>(null);
  const [error, setError] = useState<{ readonly message: string; readonly offline: boolean } | null>(null);
  const keyRef = useRef(0);
  const visibleKeyRef = useRef<number | null>(null);
  visibleKeyRef.current = visibleKey;
  const artifactId = artifact.artifactId;
  const machine = artifact.machine;
  const machineKey = machine?.nodeId ?? "";

  // oxlint-disable-next-line goat/react-effect-budget -- Opens a render (a new frame generation) for each artifact version shown; the host answers asynchronously.
  useEffect(() => {
    let cancelled = false;
    setError(null);
    void openArtifactRender(client, { artifactId, machine }, version, storage).then((answer) => {
      if (cancelled) return;
      if (!answer.ok) { setError({ message: answer.message, offline: machine !== null && isMachineOfflineReason(answer.reason) }); return; }
      const src = resolveRenderUrl(answer.value.renderUrl, hostHttpBase());
      if (!src) { setError({ message: "The artifact could not be opened.", offline: false }); return; }
      keyRef.current += 1;
      const slot: FrameSlot = { key: keyRef.current, render: answer.value, src };
      // At most the shown frame and the one fading in: an older pending frame is dropped (its port closes with it).
      setFrames((current) => [...current.filter((f) => f.key === visibleKeyRef.current), slot]);
    });
    return () => { cancelled = true; };
    // machine is named by machineKey: a new object for the same machine opens nothing new.
    // oxlint-disable-next-line react-hooks/exhaustive-deps -- machine is keyed by machineKey.
  }, [client, artifactId, machineKey, version, storage]);

  const onLoaded = (key: number) => {
    setVisibleKey(key);
    // The old frame stays under the new one until it has faded in, then goes (and its bridge with it).
    setTimeout(() => setFrames((current) => current.filter((f) => f.key >= key)), ARTIFACT_CROSSFADE_MS);
  };

  if (error && frames.length === 0) {
    if (error.offline) return <ArtifactMachineOffline machineLabel={props.machineLabel ?? machine?.name ?? machineKey} />;
    return <div className="artifact-frame-empty" data-artifact-frame-error="" role="status">{error.message}</div>;
  }
  return (
    <div className="artifact-frame-stack" data-artifact-frame-stack="">
      {frames.map((slot) => (
        <BridgedFrame key={slot.key} slot={slot} title={props.title} shown={slot.key === visibleKey} onLoaded={onLoaded} />
      ))}
      {error ? <div className="artifact-frame-notice" role="status">{error.message}</div> : null}
    </div>
  );
}
