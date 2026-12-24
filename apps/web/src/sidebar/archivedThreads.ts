// The archived threads a list shows (archived_pages/1): the host leaves them out of the card subscription, so a list that
// is open reads them in pages. On an older host every archived card is already here, and nothing is read.
import { useState, useSyncExternalStore } from "react";
import type { ArchivedThreadsQuery, ArchivedThreadsState } from "@goat2/client";
import type { HostClient } from "../host/client.ts";
import { DEFAULT_REMOTE_SEARCH_DEBOUNCE_MS } from "../palette/search.ts";

const NONE: ArchivedThreadsState = {
  supported: false, loading: false, failed: false, remaining: 0, omittedCount: 0, loaded: new Set(),
};
/** A search that waits for the person to stop typing. */
const TYPING: ArchivedThreadsState = { ...NONE, supported: true, loading: true };

/** One query's pages, read while a list shows them. A typed query starts once typing pauses, so one word is one read. */
function openPages(client: HostClient | null, key: string) {
  const query = JSON.parse(key) as ArchivedThreadsQuery;
  const pager = client?.projectPages?.archived;
  const pages = pager?.open(query);
  let typing = Boolean(query.query);
  return {
    client, key,
    more: () => { void pages?.more(); },
    read: () => !pages ? NONE : typing && pager?.supported ? TYPING : pages.getSnapshot(),
    subscribe(notify: () => void) {
      if (!pages) return () => {};
      if (!typing) return pages.subscribe(notify);
      let stop = () => {};
      const timer = setTimeout(() => {
        typing = false;
        stop = pages.subscribe(notify);
        notify();
      }, DEFAULT_REMOTE_SEARCH_DEBOUNCE_MS);
      return () => {
        clearTimeout(timer);
        stop();
      };
    },
  };
}

export function useArchivedThreads(client: HostClient | null, query: ArchivedThreadsQuery) {
  const key = JSON.stringify(query);
  const [held, setHeld] = useState(() => openPages(client, key));
  if (held.client !== client || held.key !== key) setHeld(openPages(client, key));
  return { state: useSyncExternalStore(held.subscribe, held.read, held.read), more: held.more };
}
