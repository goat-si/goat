// Lightweight entry-bundle shell mounted once in Workspace.tsx.
// Registers a lightweight HostClient/navigation getter and lazy-loads LiveVoiceWorkspaceHost
// (and its entire WebRTC/context/Orb runtime) only when a Live Voice session is active or in error.
import { lazy, Suspense, useState } from "react";
import type { HostClient } from "../host/client.ts";
import { useLatestRef } from "../lib/useLatest.ts";
import { registerLiveVoiceShellContext, useLiveVoiceHostMounted } from "./liveVoiceStore.ts";

const LazyLiveVoiceWorkspaceHost = lazy(() =>
  import("./LiveVoiceWorkspaceHost.tsx").then((m) => ({ default: m.LiveVoiceWorkspaceHost })),
);

export interface LiveVoiceWorkspaceShellProps {
  readonly client: HostClient;
  readonly activeThreadId: string | null;
  readonly activeBotId: string | null;
  readonly activeBotName: string | null;
  /** The open bot chat under the key this page stores it by (a Hub bot's chat keeps its machine). */
  readonly activeBotChatKey?: string | null | undefined;
  readonly workspaceBlocked: boolean;
  readonly onOpenVoiceSettings?: (() => void) | undefined;
  /** Opens a thread from a Live card. The call continues. */
  readonly onOpenThread?: ((threadId: string) => void) | undefined;
}

export function LiveVoiceWorkspaceShell(props: LiveVoiceWorkspaceShellProps) {
  const hostMounted = useLiveVoiceHostMounted();
  const ctxRef = useLatestRef(props);

  const [attachShell] = useState(() => (node: HTMLSpanElement | null) =>
    node ? registerLiveVoiceShellContext(() => ctxRef.current) : undefined,
  );

  return (
    <>
      <span ref={attachShell} hidden aria-hidden="true" />
      {hostMounted ? (
        <Suspense fallback={null}>
          <LazyLiveVoiceWorkspaceHost {...props} />
        </Suspense>
      ) : null}
    </>
  );
}
