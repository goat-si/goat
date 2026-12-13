// The view of a thread a link opened that this app does not hold (#5910): never the new-thread composer, which would
// let the person type into a thread they did not choose. The host is asked where the thread is (locate_thread): on
// another machine it opens there, here its card is on the way, anywhere else the view says so and offers an explicit
// way out.
import { useEffect, useState } from "react";
import { useClient } from "../../host/HostProvider.tsx";
import { threadKey } from "../../host/threadIdentity.ts";
import { useWebLocale, webT } from "../../i18n/index.ts";
import { useLatestRef } from "../../lib/useLatest.ts";
import { Button } from "../../providers/ui.tsx";

type Answer = "asking" | "local" | "missing";

export function ThreadNotFound({ threadId, onRedirect, onNewThread }: { threadId: string; onRedirect: (key: string) => void; onNewThread: () => void }) {
  const client = useClient();
  const locale = useWebLocale();
  const redirectRef = useLatestRef(onRedirect);
  const [answer, setAnswer] = useState<Answer>("asking");
  // oxlint-disable-next-line goat/react-effect-budget -- one host lookup per linked thread id with no card
  useEffect(() => {
    let live = true;
    setAnswer("asking");
    void client.locateThread(threadId).then((result) => {
      if (!live) return;
      const location = result.ok ? result.value : null;
      if (location?.outcome === "remote" && location.machine) { redirectRef.current(threadKey(threadId, location.machine)); return; }
      // The host holds it: locate_thread pins its card, which replaces this view when it arrives.
      setAnswer(location?.outcome === "local" ? "local" : "missing");
    });
    return () => { live = false; };
  }, [client, threadId]);
  if (answer !== "missing") {
    return <div data-thread-not-found-pending="" role="status" style={{ alignItems: "center", color: "var(--goat2-faint)", display: "flex", flex: 1, fontSize: 12, justifyContent: "center", minHeight: 0 }}>{webT("thread.notFound.searching", undefined, locale)}</div>;
  }
  const canGoBack = typeof window !== "undefined" && window.history.length > 1;
  return (
    <div data-thread-not-found="" role="alert" style={{ alignItems: "center", display: "flex", flex: 1, flexDirection: "column", gap: 8, justifyContent: "center", minHeight: 0, padding: 24, textAlign: "center" }}>
      <div style={{ color: "var(--goat2-ink)", fontSize: 14, fontWeight: 600 }}>{webT("thread.notFound.title", undefined, locale)}</div>
      <div style={{ color: "var(--goat2-muted)", fontSize: 12, lineHeight: "17px", maxWidth: 420 }}>{webT("thread.notFound.body", undefined, locale)}</div>
      <div style={{ display: "flex", gap: 8, marginTop: 4 }}>
        {canGoBack ? <Button onClick={() => window.history.back()}>{webT("thread.notFound.back", undefined, locale)}</Button> : null}
        <Button primary onClick={onNewThread}>{webT("thread.notFound.newThread", undefined, locale)}</Button>
      </div>
    </div>
  );
}
