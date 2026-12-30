// Adapted from v1 ChatHeader.tsx @916b5ccc1b2. A project label may be just a folder with no target.
// Cap both ancestors at a quarter each so a long parent title leaves room for the current thread.
// ThreadFrame reserves a separate column for window controls.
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
