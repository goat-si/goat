// A cloud session in the main pane, as a thread: the thread's canvas, timeline, details card and composer. Opening one reads this machine's
// record and wakes nothing.
import { useState } from "react";
import type { HostClient } from "../host/client.ts";
import { V1StartedThreadCanvas } from "../details/V1ThreadDetailsPopover.tsx";
import { useWebT } from "../i18n/index.ts";
import { V1Boundary, V1ThreadTimeline } from "../surfaces.ts";
import { useThreadFindShortcut } from "../threads/threadFindShortcut.ts";
import type { CloudSessionRef } from "../ui-state/uiState.ts";
import { CloudThreadComposer } from "./CloudThreadComposer.tsx";
import { CloudThreadDetails } from "./CloudThreadDetails.tsx";
import { asksProvider } from "./cloudLifecycle.ts";
import { cloudLines } from "./cloudLines.ts";
import { useCloudThread, type OpenCloudThread } from "./useCloudThread.ts";
import "../i18n/groups/cloudAgents.ts";

const noThread = () => {};

/** What is shown when no word of the conversation is known here. */
function emptyKey(thread: OpenCloudThread) {
  if (thread.can?.timeline === "external_only") return "cloudAgents.timeline.external" as const;
  return thread.session.lifecycle === "sleeping" && thread.message !== null ? "cloudAgents.timeline.sleeping" as const : "cloudAgents.timeline.none" as const;
}

function Conversation({ thread, composerArea }: { readonly thread: OpenCloudThread; readonly composerArea: HTMLElement | null }) {
  const t = useWebT();
  const { session, timeline, provider } = thread;
  const lines = cloudLines(session, timeline, {
    steps: (count) => t("cloudAgents.timeline.steps", { count }),
    pullRequest: (page) => t("cloudAgents.session.pullRequest") + " [" + page.replace(/^https:\/\/(github\.com\/)?/, "") + "](" + page + ")",
    failed: t("cloudAgents.state.failed"),
    ...(thread.can?.timeline === "external_only" ? { elsewhere: t("cloudAgents.timeline.external", { provider: provider.label }) } : {}),
  });
  if (lines.length === 0) {
    return <div role="status" data-cloud-empty="" className="flex min-h-0 flex-1 items-center justify-center text-center text-[13px] text-muted-foreground" style={{ paddingInlineStart: "calc(24px + var(--chat-lane-inset-start, 0px))", paddingInlineEnd: "calc(24px + var(--chat-lane-inset-end, 0px))" }}>
      {t(thread.opening ? "cloudAgents.session.checking" : emptyKey(thread), { provider: provider.label })}
    </div>;
  }
  const working = asksProvider(session.lifecycle);
  return (
    <V1Boundary data-timeline={thread.key} style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, minWidth: 0 }}>
      <div className="relative flex min-h-0 min-w-0 flex-1 flex-col bg-background">
        <V1ThreadTimeline threadId={thread.key} lines={lines} streaming={{}} stopped={!working} enableCheckpointRollback={false} enableFind onOpenThread={noThread} composerArea={composerArea} />
      </div>
    </V1Boundary>
  );
}

export function CloudThreadView({ client, sessionRef, onStartNew }: { readonly client: HostClient; readonly sessionRef: CloudSessionRef; readonly onStartNew: () => void }) {
  const t = useWebT();
  const thread = useCloudThread(client, sessionRef);
  const [composerArea, setComposerArea] = useState<HTMLElement | null>(null);
  const [stopping, setStopping] = useState(false);
  useThreadFindShortcut(thread.key);
  const { session } = thread;
  if (!session) {
    return <div role="status" data-cloud-thread="missing" className="flex flex-1 flex-col items-center justify-center gap-1 px-6 text-center text-[13px] text-muted-foreground">
      <span>{t(thread.opening ? "cloudAgents.session.checking" : "cloudAgents.session.missing")}</span>
      {thread.failure ? <span role="alert">{thread.failure.message}</span> : null}
    </div>;
  }
  const open: OpenCloudThread = { ...thread, session };
  return (
    <V1StartedThreadCanvas threadId={thread.key} card={null} details={(density) => <CloudThreadDetails thread={open} density={density} onStop={() => setStopping(true)} />}>
      <div data-chat-column="" data-cloud-thread={session.lifecycle} style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, minWidth: 0 }}>
        <Conversation thread={open} composerArea={composerArea} />
        <div ref={setComposerArea} data-chat-composer-area="" style={{ display: "flex", flexDirection: "column", flexShrink: 0, paddingInlineStart: "var(--chat-lane-inset-start, 0px)", paddingInlineEnd: "var(--chat-lane-inset-end, 0px)" }}>
          <CloudThreadComposer thread={open} stopping={stopping} onStopping={setStopping} onStartNew={onStartNew} />
        </div>
      </div>
    </V1StartedThreadCanvas>
  );
}
