// Reads one saved copy without any machine: HTML in the sandboxed frame page with no bridge, SVG as an image, everything
// else with the renderer the viewer uses. It only reads: there is nothing to edit, restore or share offline.
import { useState, type ReactNode } from "react";
import { ARTIFACT_IFRAME_PERMISSIONS_POLICY } from "@goat2/client";
import "../../i18n/groups/artifactOffline.ts";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { ARTIFACT_SHELL_PATH, attachHostedDocument } from "../ArtifactFrame.tsx";
import { previewMarkdown, svgDataUrl } from "../artifactPresentation.ts";
import type { ZoomDirection } from "../artifactZoom.ts";
import type { SavedCopy } from "./offlineCopies.ts";
import "../artifacts.css";

/** window.goat where no bridge answers, as the host gives a guest (goat2-host-assets bootstrap.rs NO_BRIDGE). */
const NO_BRIDGE = "<script>(function(){'use strict';var kept=new Map(),goat=window.goat||{};function no(){return Promise.reject(new Error('no_live_channel'));}function add(name,value){try{Object.defineProperty(goat,name,{value:Object.freeze(value),enumerable:true});}catch(_){}}add('storage',{get:function(k){k=String(k);return Promise.resolve(kept.has(k)?kept.get(k):null);},set:function(k,v){kept.set(String(k),String(v));return Promise.resolve(null);},delete:function(k){return Promise.resolve(kept.delete(String(k)));},keys:function(){return Promise.resolve(Array.from(kept.keys()));}});add('ai',{complete:no,json:no,limits:no});window.goat=goat;})();</script>";

/** The document with NO_BRIDGE ahead of its own scripts, after a doctype so it keeps its standards mode. */
export function offlineDocument(html: string): string {
  const doctype = /^[\ufeff\s]*<!doctype[^>]*>/i.exec(html)?.[0] ?? "";
  return doctype + NO_BRIDGE + html.slice(doctype.length);
}

function OfflineFrame({ copy, onZoom }: { readonly copy: SavedCopy; readonly onZoom: ((direction: ZoomDirection) => void) | undefined }) {
  const t = useWebT();
  const [failed, setFailed] = useState(false);
  // Listens from the moment the frame is in the page, before its document can say that it is ready.
  const attach = (iframe: HTMLIFrameElement | null) => (iframe ? attachHostedDocument(iframe, Promise.resolve(offlineDocument(copy.text)), () => setFailed(true), onZoom) : undefined);
  if (failed) return <div className="artifact-frame-empty" role="alert">{t("artifactOffline.unreadable")}</div>;
  return <iframe ref={attach} className="artifact-frame" data-offline-frame="" data-shown="true" title={copy.entry.title} sandbox="allow-scripts allow-forms" allow={ARTIFACT_IFRAME_PERMISSIONS_POLICY} referrerPolicy="no-referrer" src={ARTIFACT_SHELL_PATH} />;
}

export function OfflineArtifactReader({ copy, renderMarkdown, actions, onZoom }: { readonly copy: SavedCopy; readonly renderMarkdown: (text: string) => ReactNode; readonly actions?: ReactNode; readonly onZoom?: ((direction: ZoomDirection) => void) | undefined }) {
  const t = useWebT();
  const locale = useWebLocale();
  const { entry, text } = copy;
  const saved = new Date(entry.savedAtMs).toLocaleString(locale, { dateStyle: "medium", timeStyle: "short" });
  const markdown = previewMarkdown(entry.kind, text);
  return (
    <div className="artifact-offline-reader" data-offline-copy={entry.artifactId} data-offline-version={entry.version}>
      <div className="artifact-viewer-banner" role="status">
        <span>{t("artifactOffline.copy", { version: entry.version, machine: entry.machineName, date: saved })}</span>
        <span className="artifact-header-spacer" />
        {actions}
      </div>
      <div className="artifact-viewer-body" data-artifact-body="preview" data-artifact-kind={entry.kind} tabIndex={-1}>
        {entry.kind === "html" ? <div className="artifact-frame-stack"><OfflineFrame key={entry.key + entry.version} copy={copy} onZoom={onZoom} /></div>
          : entry.kind === "svg" ? <div className="artifact-viewer-scroll"><img className="artifact-offline-drawing" alt={entry.title} src={svgDataUrl(text)} /></div>
          : markdown !== null ? <div className="artifact-viewer-scroll" data-artifact-text="">{renderMarkdown(markdown)}</div>
          : <div className="artifact-viewer-scroll"><pre data-artifact-text="">{text}</pre></div>}
      </div>
    </div>
  );
}
