import { useEffect, useState } from "react";
import { useLatestRef } from "../lib/useLatest";
import type { IssueExecute, IssueResult, IssueTarget } from "./IssueWriteControls.tsx";

export type IssueCapabilities = Extract<IssueResult, { kind: "capabilities" }>;
export type IssueCandidates = Extract<IssueResult, { kind: "candidates" }>;
export interface IssueOptions { readonly capabilities: IssueCapabilities | null; readonly candidates: IssueCandidates | null; readonly failed: boolean }
const NONE: IssueOptions = { capabilities: null, candidates: null, failed: false };

// Refresh when `again` changes, retaining the last answer only for the same repository key (`of`).
// Wait for both a target and readiness before asking the host.
export function useIssueOptions(execute: IssueExecute, target: IssueTarget | null, { of, again = "", ready = true, candidates = false }: {
  readonly of: string; readonly again?: string; readonly ready?: boolean; readonly candidates?: boolean;
}): IssueOptions {
  const [answer, setAnswer] = useState<{ readonly of: string; readonly options: IssueOptions } | null>(null);
  const executeRef = useLatestRef(execute);
  const asks = target !== null && ready;
  // ratchet-allow react-effect-hooks -- issue capabilities are fetched when a form or preview opens, and stale results are discarded.
  useEffect(() => {
    if (!target || !asks) return;
    let cancelled = false;
    const keep = (change: (last: IssueOptions) => IssueOptions) => {
      if (!cancelled) setAnswer((last) => ({ of, options: change(last?.of === of ? last.options : NONE) }));
    };
    void executeRef.current(target, { kind: "capabilities" }).then((result) => {
      if (cancelled || result.kind !== "capabilities") return;
      keep((last) => ({ ...last, capabilities: result, failed: false }));
      if (!candidates || !result.metadata) return;
      void executeRef.current({ ...target, expectedAccountId: result.accountId }, { kind: "candidates" }).then(
        (options) => { if (options.kind === "candidates") keep((last) => ({ ...last, candidates: options })); },
        () => keep((last) => ({ ...last, failed: true })),
      );
    }, () => keep(() => ({ ...NONE, failed: true })));
    return () => { cancelled = true; };
  }, [of, again, asks]);
  return target !== null && answer?.of === of ? answer.options : NONE;
}
