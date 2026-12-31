import { ARTIFACT_SHELL_PATH, attachHostedDocument, HOSTED_DOCUMENT_LOADS } from "../artifacts/ArtifactFrame.tsx";
import { goatAppsStore } from "./GoatAppsStore.ts";
import type { InstalledGoatApp } from "./types.ts";
import type { AppsHttpTransport } from "./appsApi.ts";

// The frame creates the port before app scripts run. A later document in the same window cannot receive it.
const bootstrap = `<script>(function(){
  const channel = new MessageChannel(), port = channel.port1, listeners = new Set();
  let selection;
  port.onmessage = ({data}) => {
    if (data.theme) {
      for (const [key, value] of Object.entries(data.theme)) document.documentElement.style.setProperty(key,value);
    } else {
      selection = data;
      for (const listener of listeners) listener(data);
    }
  };
  const goat = window.goat ||= {};
  Object.defineProperty(goat, 'sidebar', {enumerable:true, value:Object.freeze({
    setItems(items) { port.postMessage({items}); },
    onOpen(fn) { listeners.add(fn); if (selection) fn(selection); return () => listeners.delete(fn); }
  })});
  parent.postMessage({type:'goat.sidebar.hello'},'*',[channel.port2]);
  addEventListener('error',()=>port.postMessage({paused:true}));
  addEventListener('unhandledrejection',()=>port.postMessage({paused:true}));
  addEventListener('load',()=>port.postMessage({ready:true}),{once:true});
})();</script>`;

async function readDocument(transport: AppsHttpTransport, url: string, signal: AbortSignal, panel: boolean) {
  const src = new URL(url, transport.base);
  if (src.origin !== new URL(transport.base).origin || !src.pathname.startsWith("/api/artifacts/render/")) {
    throw new Error("invalid_render");
  }
  const response = await transport.fetcher(src.href, { cache: "no-store", credentials: "omit", redirect: "error", signal });
  if (!response.ok || !/^text\/html\b/i.test(response.headers.get("content-type") ?? "")) throw new Error("invalid_render");
  const html = await response.text();
  const style = panel ? "<style>body{margin:0;color:var(--fg-primary);background:var(--surface-sidebar);font:13px system-ui,sans-serif}</style>" : "";
  return html.replace(/^(\s*<!doctype[^>]*>)?/i, "$&" + bootstrap + style);
}

export function attachSidebarDocument(
  frame: HTMLIFrameElement, app: InstalledGoatApp, slot: "sidebar" | "tab" | "right_dock",
  transport: AppsHttpTransport, url: string, pause: () => void, ready?: () => void,
) {
  const controller = new AbortController();
  const owner = goatAppsStore.generation;
  const appId = app.manifest.id;
  const current = () => !controller.signal.aborted && owner === goatAppsStore.generation &&
    goatAppsStore.getSnapshot().installed.some(a => a.manifest.id === appId &&
      a.bundleId === app.bundleId && a.source.commitSha === app.source.commitSha);
  let port: MessagePort | undefined;
  let loads = 0;
  let last = 0;
  const sync = () => {
    const selection = goatAppsStore.getSnapshot().selection;
    if (!port || !current() || selection?.appId !== appId || selection.slot !== slot || selection.seq === last) return;
    last = selection.seq;
    port.postMessage({ id: selection.item.id, payload: selection.item.payload });
  };
  const theme = () => {
    const css = getComputedStyle(frame);
    const tokens = ["--surface-sidebar", "--surface-row-hover", "--fg-primary", "--fg-muted", "--fg-faint", "--border-subtle", "--hairline-width"];
    port?.postMessage({ theme: Object.fromEntries(tokens.map(key => [key, css.getPropertyValue(key)])) });
  };
  const observer = new MutationObserver(theme);
  const hello = (event: MessageEvent) => {
    if (port || event.source !== frame.contentWindow || event.origin !== "null" || event.data?.type !== "goat.sidebar.hello") return;
    port = event.ports[0];
    if (!port) return pause();
    port.onmessage = ({data}) => {
      if (!current()) return;
      if (slot !== "sidebar" && Array.isArray(data?.items)) goatAppsStore.publish(appId, data.items);
      if (slot === "sidebar" && data?.paused === true) pause();
      if (data?.ready === true) ready?.();
    };
    observer.observe(document.documentElement, { attributes: true, attributeFilter: ["class","style","data-theme"] });
    theme();
    sync();
  };
  const doc = readDocument(transport, url, controller.signal, slot === "sidebar").catch(() => {
    if (!controller.signal.aborted) pause();
    return "";
  });
  const detach = attachHostedDocument(frame, doc, pause);
  const stop = goatAppsStore.subscribe(sync);
  const onLoad = () => { if (++loads > HOSTED_DOCUMENT_LOADS) { port?.close(); pause(); } };
  window.addEventListener("message", hello);
  frame.addEventListener("load", onLoad);
  if (slot === "sidebar") frame.src = ARTIFACT_SHELL_PATH;
  return () => {
    controller.abort();
    observer.disconnect();
    stop();
    detach();
    port?.close();
    window.removeEventListener("message", hello);
    frame.removeEventListener("load", onLoad);
  };
}
