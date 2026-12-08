import { ForkParentNotice } from "./ForkParentNotice";
import type { ForkParentReader } from "./forkParentTypes";
import { useEffect, useId, useState } from "react";
import type { HostClient } from "../../../../host/client";
import { useWebT } from "../../../../i18n";
import { Input } from "../../../components/ui/input";

export function PrBasePicker({ client, cwd, threadId, head, value, onChange, loadParent, targetParent = false, onTargetParent }: {
  client: HostClient; cwd: string; threadId: string | null; head: string | null;
  value: string; onChange: (value: string) => void; loadParent?: ForkParentReader | undefined; targetParent?: boolean; onTargetParent?: ((value: boolean) => void) | undefined;
}) {
  const t = useWebT();
  const searchId = useId();
  const [query, setQuery] = useState("");
  const [parentRemote, setParentRemote] = useState<string | null>(null);
  const listKey = JSON.stringify([cwd, threadId, head, query, targetParent, parentRemote]);
  const [branchState, setBranchState] = useState<{ key: string; branches: string[]; error: boolean } | null>(null);
  const branches = branchState?.key === listKey ? branchState.branches : [];
  const error = branchState?.key === listKey && branchState.error;
  // ratchet-allow react-effect-hooks -- on-demand bounded branch read follows picker scope and search
  useEffect(() => {
    let cancelled = false;
    const scope = { cwd, ...(threadId ? { threadId } : {}) };
    void (async () => {
      const initial = await client.listRefs({ ...scope, refKind: "remote", limit: 1, includeMatchingRemoteRefs: true });
      if (!initial.ok || !initial.value.primaryRemote) throw new Error("Remote unavailable");
      const remote = targetParent ? parentRemote : initial.value.primaryRemote;
      if (!remote) return;
      const prefix = `${remote}/`;
      const names: string[] = [];
      let cursor: number | undefined;
      for (let page = 0; page < 5; page++) {
        const term = query.trim();
        const result = await client.listRefs({ ...scope, refKind: "remote", limit: 200, includeMatchingRemoteRefs: true, ...(term ? { query: term } : {}), ...(cursor !== undefined ? { cursor } : {}) });
        if (!result.ok) throw new Error("Branches unavailable");
        names.push(...result.value.refs.filter((ref) => ref.remoteName === remote && ref.name.startsWith(prefix))
          .map((ref) => ref.name.slice(prefix.length)).filter((name) => targetParent || name !== head));
        if (result.value.nextCursor === null) break;
        cursor = result.value.nextCursor;
      }
      if (!cancelled) setBranchState({ key: listKey, branches: names, error: false });
    })().catch(() => { if (!cancelled) setBranchState({ key: listKey, branches: [], error: true }); });
    return () => { cancelled = true; };
  }, [client, cwd, threadId, head, query, targetParent, parentRemote, listKey]);
  return <div className="space-y-1">
    <label className="text-sm font-medium" htmlFor={searchId}>{t("forge.baseBranch")}</label>
    <Input id={searchId} value={query} maxLength={128} onChange={(event) => setQuery(event.target.value)} placeholder={t("forge.searchBaseBranches")} />
    <select aria-label={t("forge.baseBranch")} value={value} onChange={(event) => onChange(event.target.value)} className="w-full rounded-md border border-border bg-background p-2 text-sm text-foreground">
      <option value="">{t("forge.automaticBase")}</option>
      {value && !branches.includes(value) ? <option value={value}>{value}</option> : null}
      {branches.map((branch) => <option key={branch} value={branch}>{branch}</option>)}
    </select>
    {error ? <p className="text-xs text-muted-foreground">{t("forge.baseBranchesUnavailable")}</p> : null}
    {loadParent ? <ForkParentNotice cwd={cwd} threadId={threadId} load={loadParent} targetParent={targetParent} onTargetParent={onTargetParent ? (value) => { onChange(""); setQuery(""); onTargetParent(value); } : undefined} onParentRemote={setParentRemote} /> : null}
  </div>;
}
