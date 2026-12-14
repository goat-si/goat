import type { ReactNode } from "react";
import { AfterFirstPaint, TransitionRows } from "../../components/ui/TransitionRows";
import { useSafeGT } from "../../i18n/safeGT";
import { WorkspaceTabHeader, WorkspaceTabHeaderTitle } from "./WorkspaceTabHeader";
import { localizedWorkspaceTabLabel } from "./workspace-tab-labels";
import type { WorkspaceTab } from "./workspace-tabs-state";

/** Threads keeps its real title and search above the cold body. Its filter row stays mounted inside Home. */
export function WorkspaceTabBody(props: {
  readonly tab: WorkspaceTab | "settings";
  readonly onOpenAccountMenu: () => void;
  readonly children: ReactNode;
}) {
  const gt = useSafeGT();
  return (
    <AfterFirstPaint
      fallback={
        <>
          {props.tab !== "threads" && props.tab !== "settings" ? (
            <WorkspaceTabHeader
              onOpenAccountMenu={props.onOpenAccountMenu}
              title={<WorkspaceTabHeaderTitle>{localizedWorkspaceTabLabel(props.tab, gt)}</WorkspaceTabHeaderTitle>}
              trailing={null}
            />
          ) : null}
          <TransitionRows />
        </>
      }
    >
      {props.children}
    </AfterFirstPaint>
  );
}
