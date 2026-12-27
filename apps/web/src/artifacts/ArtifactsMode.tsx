// GOAT Artifacts P1-D: the rail's Artifacts destination (mode "artifacts"), the artifact library over every machine the
// host reaches (docs/design/artifacts-library.md). Browsing, the sidebar sorts the library into views, purposes, kinds,
// projects and machines and the well lists what is left of it; with an artifact open (the page's own panel fills the
// well, owner 2026-12-09) the sidebar lists the same artifacts, so the next one is a click away. Nothing opens by itself.
import { useState, type KeyboardEvent, type ReactNode } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { openArtifactInThreadPanel, replaceArtifactInThreadPanel, SidebarResizeHandle, useThreadPanelArtifact, useThreadRightPanel, useThreadSidebarWidth, V1Boundary, V1ThreadRightPanel } from "../surfaces.ts";
import { libraryFilterKey } from "../host/artifacts.ts";
import { useClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { useStableCallback } from "../lib/useLatest.ts";
import * as P from "../paper/parts.tsx";
import { RAIL_WIDTH, useTitlebarLeftLayout } from "../shell/TopBar.tsx";
import { consumeEscape } from "../ui-state/escapeStack.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { useArtifactsFeed } from "./api.ts";
import { useArtifactMachines } from "./artifactMachines.ts";
import { LibraryBackIcon } from "./library/LibraryIcons.tsx";
import { LibraryHead, LibraryResults } from "./library/LibraryResults.tsx";
import { LibraryNotices } from "./library/LibraryStates.tsx";
import { LibrarySidebar } from "./library/LibrarySidebar.tsx";
import { LibraryTools } from "./library/LibraryTools.tsx";
import type { LibraryRow } from "./library/libraryModel.ts";
import { useLibraryState } from "./library/libraryState.ts";
import { projectTitleOfThreads } from "./library/projectTitles.ts";
import { useArtifactLibrary } from "./library/useArtifactLibrary.ts";
import { useLibraryActions } from "./library/useLibraryActions.tsx";
import type { ItemsPosition } from "./library/VirtualItems.tsx";
import { ARTIFACTS_PAGE_PANEL_ID, artifactPanelTab } from "./navigation.ts";
import "./artifacts.css";
import "./library/library.css";

export interface ArtifactsModeProps {
  readonly top: ReactNode;
  readonly rail: ReactNode;
  readonly wrapSidebar?: ((content: ReactNode) => ReactNode) | null | undefined;
  /** The title of a project on this machine. */
  readonly projectTitle: (machine: MachineRef | null, projectId: string) => string | null;
  readonly now: () => Date;
}

const LOCAL_ONLY: readonly (MachineRef | null)[] = [null];
const NONE: readonly (MachineRef | null)[] = [];

export function ArtifactsMode(props: ArtifactsModeProps) {
  const client = useClient();
  const t = useWebT();
  const known = useArtifactMachines();
  const feed = useArtifactsFeed(client);
  const state = useLibraryState();
  const machines = feed.remote ? known : LOCAL_ONLY;
  const projectTitle = useStableCallback((machine: MachineRef | null, projectId: string) =>
    (machine === null ? props.projectTitle(null, projectId) : null) ?? projectTitleOfThreads(client.getSnapshot().state.cards, machine, projectId));
  const library = useArtifactLibrary(client, feed, feed.known && feed.available ? machines : NONE, state, projectTitle);
  const actions = useLibraryActions(client, feed, state.view, library.rows);
  const [row, setRow] = useState<HTMLDivElement | null>(null);
  // Where the list was left, for the way back from an artifact.
  const [position] = useState<ItemsPosition>(() => ({ scrollTop: 0, key: null }));
  const titlebarLayout = useTitlebarLeftLayout();
  const sidebarWidth = useThreadSidebarWidth({ insetLeft: titlebarLayout.insetLeft, railWidth: RAIL_WIDTH });
  const panel = useThreadRightPanel(ARTIFACTS_PAGE_PANEL_ID);
  const activeKey = useThreadPanelArtifact(ARTIFACTS_PAGE_PANEL_ID);
  const onOpen = useStableCallback((item: LibraryRow, newTab: boolean) => {
    (newTab ? openArtifactInThreadPanel : replaceArtifactInThreadPanel)(ARTIFACTS_PAGE_PANEL_ID, artifactPanelTab({ artifactId: item.artifact.artifactId, machine: item.machine, title: item.artifact.title }));
  });
  const browsing = !panel.open;
  // Another choice asks other machines: what was held for the last one goes with it.
  const notices = <LibraryNotices key={JSON.stringify([libraryFilterKey(state), state.project?.key ?? null, state.machine])} library={library} />;
  const results = (
    <LibraryResults
      client={client} known={feed.known} library={library} state={state} actions={actions} layout={browsing ? state.layout : "side"}
      position={position} openKey={browsing ? null : activeKey} projectTitle={projectTitle}
      minute={Math.floor(props.now().getTime() / 60_000)} onOpen={onOpen}
    />
  );
  const onSideKey = (event: KeyboardEvent) => {
    if (event.key !== "Escape" || event.defaultPrevented || isImeComposingEvent(event)) return;
    consumeEscape(event);
    panel.close();
  };
  const sidebarContent = (
    <P.Sidebar>
      {browsing ? <LibrarySidebar state={state} counts={library.counts} machines={machines} /> : (
        <nav className="library-side" data-artifacts-sidebar="" aria-label={t("artifacts.list.aria")} onKeyDown={onSideKey}>
          <div className="library-side-top">
            <button type="button" className="library-back" data-artifacts-back="" onClick={panel.close}><LibraryBackIcon /><span>{t("artifacts.library.back")}</span></button>
            {notices}
          </div>
          <LibraryHead state={state} library={library} actions={actions} />
          {results}
        </nav>
      )}
    </P.Sidebar>
  );
  const sidebar = props.wrapSidebar ? props.wrapSidebar(sidebarContent) : (
    <div data-resizable-sidebar="">
      {sidebarContent}
      <SidebarResizeHandle width={sidebarWidth.width} minWidth={sidebarWidth.minWidth} maxWidth={sidebarWidth.maxWidth} onCommitWidth={sidebarWidth.setWidth} onReset={sidebarWidth.resetWidth} />
    </div>
  );
  const main = (
    <div data-workspace-row="" data-artifacts-page-row="" ref={setRow} className="artifact-page-row">
      {!browsing ? null : feed.known && !feed.available ? (
        <div className="library-empty" role="status" data-artifacts-off="">{t("artifacts.list.off")}</div>
      ) : (
        <main className="library-page" data-artifacts-library="" aria-label={t("artifacts.list.aria")}>
          <LibraryTools state={state} />
          <LibraryHead state={state} library={library} actions={actions}>{notices}</LibraryHead>
          {results}
        </main>
      )}
      <V1Boundary data-right-panel-column="" data-artifacts-page-panel="" style={{ display: "flex", flex: panel.open ? "1 1 0%" : "none", height: "100%", minWidth: 0, ["--workspace-topbar-height" as string]: "40px" }}>
        <V1ThreadRightPanel threadId={ARTIFACTS_PAGE_PANEL_ID} cwd={null} container={row} fullPane ownsDesktopTitleBar={false} />
      </V1Boundary>
    </div>
  );
  return <P.Frame top={props.top} rail={props.rail} sidebar={sidebar} main={main} />;
}
