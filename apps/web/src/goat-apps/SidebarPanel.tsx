import { useState } from "react";
import { ARTIFACT_IFRAME_PERMISSIONS_POLICY } from "@goat2/client";
import { artifactRenderShell } from "../artifacts/api.ts";
import { useWebT } from "../i18n/index.ts";
import { useStableCallback } from "../lib/useLatest.ts";
import { callAppsRpc, closeGoatAppRender, resolveAppsHttpTransport } from "./appsApi.ts";
import { attachSidebarDocument } from "./sidebarFrame.ts";
import type { AppOpenRender, AppSidebar, InstalledGoatApp } from "./types.ts";

export function SidebarPanel({ app, spec }: {
  app: InstalledGoatApp; spec: Extract<AppSidebar, { mode: "micro_frame" }>;
}) {
  const { id: appId, name } = app.manifest;
  const t = useWebT();
  const [paused, setPaused] = useState(false);
  const attach = useStableCallback((frame: HTMLIFrameElement | null) => {
    if (!frame) return;
    const transport = resolveAppsHttpTransport();
    const pause = () => setPaused(true);
    if (!transport) return pause();
    const controller = new AbortController();
    let cleanup: (() => void) | undefined;
    let generation: number | undefined;
    const timeout = setTimeout(pause, 10000);
    void callAppsRpc("open", { appId, shell: artifactRenderShell(), slot: "sidebar" }, json =>
      (json.render ?? json) as AppOpenRender & { slot?: string }, { transport, signal: controller.signal }
    ).then(result => {
      if (controller.signal.aborted) return;
      if (!result.ok) return pause();
      const render = result.value;
      if (!Number.isSafeInteger(render.frameGeneration)) return pause();
      generation = render.frameGeneration;
      const caps = render.capabilities;
      if (render.slot !== "sidebar" || render.bridgeHandle || !render.renderUrl ||
        caps?.storage !== false || caps.composerChip !== false || caps.tools !== false ||
        caps.ai || render.tools || render.composerChip) return pause();
      cleanup = attachSidebarDocument(frame, app, "sidebar", transport, render.renderUrl, pause, () => clearTimeout(timeout));
    });
    return () => {
      clearTimeout(timeout);
      controller.abort();
      cleanup?.();
      if (generation !== undefined) void closeGoatAppRender(appId, generation, transport);
    };
  });
  const height = Number.isFinite(spec.height) ? Math.max(56, Math.min(240, spec.height ?? 160)) : 160;
  return <div className="goat-sidebar-panel" style={{ height }}>
    {paused ? <div role="alert">{t("goatApps.sidebar.paused")} · <button type="button" onClick={() => setPaused(false)}>
      {t("goatApps.sidebar.reload")}</button></div> :
      <iframe title={name} ref={attach} sandbox="allow-scripts" referrerPolicy="no-referrer" allow={ARTIFACT_IFRAME_PERMISSIONS_POLICY} />}
  </div>;
}
