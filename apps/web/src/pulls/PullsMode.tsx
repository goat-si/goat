// Dedicated full-screen Pull Requests mode (`mode: "pulls"`, `/pull-requests`).
// Renders GOAT 1's Pulls workspace in the main area without altering the left sidebar or thread right panel.
import { useEffect, type ReactNode } from "react";
import type { Project } from "@goat2/contracts-rs";
import { setV1Location, V1Boundary, V1PullRequestsScreen } from "@v1/surfaces";
import * as P from "../paper/parts.tsx";
import { canGoBackInUiHistory } from "../ui-state/history.ts";

export interface PullsModeProps {
  readonly top: ReactNode;
  readonly rail: ReactNode;
  readonly projects: ReadonlyArray<Pick<Project, "id" | "title" | "workspaceRoot" | "archivedAt" | "deletedAt">>;
  readonly projectsUnavailable: string | null;
  readonly onExit: () => void;
}

export function PullsMode({
  top,
  rail,
  projects,
  projectsUnavailable,
  onExit,
}: PullsModeProps) {
  // ratchet-allow react-effect-hooks -- syncs lifted v1 location to /pull-requests while Pulls mode is mounted
  useEffect(() => {
    setV1Location({ pathname: "/pull-requests", search: {} });
    return () => setV1Location({ pathname: "/settings/providers", search: {} });
  }, []);

  // ratchet-allow react-effect-hooks -- mirrors GOAT 1 AppSidebarLayout unclaimed Escape leaving /pull-requests via history back
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.repeat || event.isComposing || event.key !== "Escape") {
        return;
      }
      if (
        document.querySelector(
          '[role="dialog"], [data-command-palette-open="true"], [data-popup][data-open], [data-pulls-detail-pane]',
        )
      ) {
        return;
      }
      event.preventDefault();
      if (document.activeElement instanceof HTMLElement) {
        document.activeElement.blur();
      }
      if (canGoBackInUiHistory()) {
        window.history.back();
        return;
      }
      onExit();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [onExit]);

  return (
    <P.Frame
      top={top}
      rail={rail}
      sidebar={null}
      main={
        <V1Boundary
          data-pulls-main=""
          style={{
            display: "flex",
            flex: 1,
            flexDirection: "column",
            minHeight: 0,
            height: "100%",
          }}
        >
          <V1PullRequestsScreen
            projects={projects}
            projectsUnavailable={projectsUnavailable}
          />
        </V1Boundary>
      }
    />
  );
}
