// GOAT 2 seam (lane F, gap G11): the open thread's header breadcrumb, v1 ChatHeader.tsx's markup at 916b5ccc1b2
// (:330-372 container and project crumb, :421 title item) with the lifted WorkspaceBreadcrumb and MiddleTruncate, so the
// project name middle-truncates inside half the row and the title takes the rest and ellipsizes before the window controls.
// GOAT 2 differences: the project crumb is plain text with the full name on hover (v1 makes it a "New thread in
// <project>" button; a GOAT 2 card's project can be a folder name with no host project to target yet), and the title is
// plain text (v1's title button opens the thread actions menu and renames on double click; GOAT 2 has those on the
// sidebar row). The row has no right padding: v1's pr-24 / pr-10 (right panel open) keeps the panel controls clear of a
// row that also holds notes and side chat, while GOAT 2's ThreadFrame gives every header control its own column
// (data-window-controls) beside this one.
// Width budget (owner report 2026-12-09): the open thread's title gets the room first. With a parent crumb each
// ancestor (project, parent) is capped at a quarter of the row (and a fixed rem cap on wide rows), so a long parent title
// (a first-message fallback can run past 100 characters) ellipsizes with its full text in the tooltip, and the title
// keeps the larger share of the row instead of shrinking to its 40px floor.
import { MiddleTruncate } from "./components/ui/middle-truncate";
import { WorkspaceBreadcrumb, WorkspaceBreadcrumbItem, WorkspaceBreadcrumbSeparator, WorkspaceBreadcrumbText } from "./components/WorkspaceBreadcrumb";
import { V1Boundary } from "./V1Boundary";
import { useWebT } from "./i18n/index.ts";
import { HintTooltip } from "./HintTooltip.tsx";

export function ThreadHeaderBreadcrumb({ project, title, parent, launchedBy, onOpenThread }: { project: string; title: string; parent?: { threadId: string; title: string } | null; launchedBy?: { readonly threadId: string; readonly title?: string | null; readonly threadTitle?: string | null } | null; onOpenThread?: (id: string) => void }) {
  const t = useWebT();
  const effectiveParent = parent ?? (launchedBy?.threadId ? { threadId: launchedBy.threadId, title: launchedBy.title ?? launchedBy.threadTitle ?? t("thread.breadcrumb.parentFallback") } : null);
  const showParent = effectiveParent !== null && onOpenThread !== undefined;
  return (
    <V1Boundary data-thread-header="" style={{ display: "flex", flex: "1 1 0%", minWidth: 0 }}>
      {/* UX audit R12: with no room for text (a narrow window) the breadcrumb turns transparent as a whole; otherwise the
          project and title shrink to nothing and only the "/" between them stays, a stray mark after the logo. It stays in
          the accessibility tree (the thread's heading, the parent thread button) and shows again while it holds focus. */}
      <div className="@container/thread-header flex min-w-0 flex-1 items-center gap-2 sm:gap-3">
        <WorkspaceBreadcrumb ariaLabel={t("thread.breadcrumb.aria")} className="flex-1 overflow-clip [overflow-clip-margin:2px] @max-[4rem]/thread-header:opacity-0 @max-[4rem]/thread-header:focus-within:opacity-100">
          {project ? (
            <>
              {/* Under 8rem the title gets the whole row: the project was cut to a letter or less beside its "/". */}
              <WorkspaceBreadcrumbItem className={(showParent ? "max-w-[min(12rem,25%)] shrink" : "max-w-1/2 shrink") + " @max-[8rem]/thread-header:hidden"}>
                <span data-thread-header-project="" className="inline-flex min-w-0 max-w-full items-center rounded-sm font-normal text-muted-foreground">
                  <MiddleTruncate data-slot="workspace-breadcrumb-text" value={project} showTitle={false} variant="cap-aligned" />
                </span>
              </WorkspaceBreadcrumbItem>
              <WorkspaceBreadcrumbSeparator className="@max-[8rem]/thread-header:hidden">
                <WorkspaceBreadcrumbText>/</WorkspaceBreadcrumbText>
              </WorkspaceBreadcrumbSeparator>
            </>
          ) : null}
          {/* v1 ChatHeader.tsx:373-420 @ 916b5ccc1b2: navigate back through the parent crumb. */}
          {showParent ? <>
            <WorkspaceBreadcrumbItem className="max-w-[min(16rem,25%)] shrink">
              <HintTooltip label={effectiveParent.title}><button type="button" className="min-w-0 truncate" onClick={() => onOpenThread(effectiveParent.threadId)}><WorkspaceBreadcrumbText>{effectiveParent.title}</WorkspaceBreadcrumbText></button></HintTooltip>
            </WorkspaceBreadcrumbItem>
            <WorkspaceBreadcrumbSeparator />
          </> : null}
          <WorkspaceBreadcrumbItem current className="min-w-10 flex-1">
            <HintTooltip label={title}>
              <h2 data-thread-header-title="" className="min-w-0">
                <WorkspaceBreadcrumbText>{title}</WorkspaceBreadcrumbText>
              </h2>
            </HintTooltip>
          </WorkspaceBreadcrumbItem>
        </WorkspaceBreadcrumb>
      </div>
    </V1Boundary>
  );
}
