// What the host says about writing issues in one repository: the account it writes as, what that account may do, and the
// labels and assignees to choose from. An answer counts only for the repository it was asked for.
import { useEffect, useState } from "react";
import { useLatestRef } from "../lib/useLatest";
import type { IssueExecute, IssueResult, IssueTarget } from "./IssueWriteControls.tsx";

export type IssueCapabilities = Extract<IssueResult, { kind: "capabilities" }>;
export type IssueCandidates = Extract<IssueResult, { kind: "candidates" }>;
export interface IssueOptions { readonly capabilities: IssueCapabilities | null; readonly candidates: IssueCandidates | null; readonly failed: boolean }
const NONE: IssueOptions = { capabilities: null, candidates: null, failed: false };

/**
 * `of` names what is asked about; an answer for another name is never returned. A change of `again` asks once more and
 * leaves the last answer in place until the next one. Nothing is asked without a target or while not `ready`.
 */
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
