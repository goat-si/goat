import { lazy, Suspense, useState, type ReactNode } from "react";
import type { ThreadFindMatch } from "../components/chat/threadFind.ts";
import { ThreadFindTimelineContext } from "../components/chat/ThreadFindProvider.tsx";
import { useThreadFindStore } from "../components/chat/threadFindStore.ts";
import type { ThreadFindProps } from "./ThreadFind.tsx";

export interface ThreadFindContextValue {
  readonly findOpen: boolean;
  readonly findExpanded: boolean;
  readonly findQuery: string;
  readonly activeFindMatch: ThreadFindMatch | null;
  readonly findNavigationId: number;
}

const CLOSED_FIND_CONTEXT: ThreadFindContextValue = {
  findOpen: false,
  findExpanded: false,
  findQuery: "",
  activeFindMatch: null,
  findNavigationId: 0,
};

const AsyncThreadFind = lazy(() =>
  import("./ThreadFind.tsx").then((m) => ({ default: m.ThreadFind })),
);

export function LazyThreadFind({ children, ...props }: ThreadFindProps): ReactNode {
  const open = useThreadFindStore((s) => props.enabled && s.threadKey === props.threadKey);
  const [ctx, setCtx] = useState<ThreadFindContextValue>(CLOSED_FIND_CONTEXT);
  return (
    <ThreadFindTimelineContext.Provider value={open ? ctx : CLOSED_FIND_CONTEXT}>
      {children}
      {open ? (
        <Suspense fallback={null}>
          <AsyncThreadFind {...props} onContextChange={setCtx}>
            {null}
          </AsyncThreadFind>
        </Suspense>
      ) : null}
    </ThreadFindTimelineContext.Provider>
  );
}
