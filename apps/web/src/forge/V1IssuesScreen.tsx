import { useEffect, useRef, useState } from "react";
import type { IssueListItem, IssueRef, IssueSearchInput } from "@goat2/contracts-rs";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { uiTimeLocale } from "../timestampFormat.ts";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
import { RefreshIcon } from "../components/ui/refresh-icon";
import { ScrollArea } from "../components/ui/scroll-area";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip";
import { WorkspacePageContainer } from "../components/WorkspacePageContainer";
import { ForgeListViewSwitch } from "./ForgeListViewSwitch.tsx";
import { PullRequestLabelChip } from "./V1PullRequestDetailHeader.tsx";
import { V1IssueDetailSurface } from "./V1IssueDetailSurface.tsx";
import { IssueCreatedNotice, NewIssueButton, type CreatedIssue, type IssueRepository } from "./IssueWriteControls.tsx";
import { issueExecutor, useIssueWrite } from "./issueWritePort.ts";
import { captureUnknownIssueCreate, clearRefreshedIssueCreate } from "./issueCreateGuard.ts";
import { recheckIssueCreate } from "./issueCreateRecheck.ts";
import type { ForgePort } from "./forgePort.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";

type Project = { id: string; title: string; workspaceRoot: string };
export type IssueListFilters = { readonly projectId: string; readonly query: string; readonly state: "open" | "closed"; readonly assigned: boolean };
const DEFAULT_FILTERS: IssueListFilters = { projectId: "", query: "", state: "open", assigned: false };
/** The person types in the sidebar's search; the list follows once they pause (as the pull request list does). */
const SEARCH_PAUSE_MS = 220;
/**
 * With onFiltersChange the page's sidebar holds the filters and every change of them applies at once. Alone, the form
 * holds them and applies them with its button.
 */
export function V1IssuesScreen({ port, projects, repositories, version, onBack, filters: givenFilters, onFiltersChange, submitVersion = 0 }: { port: ForgePort; projects: readonly Project[]; repositories: readonly IssueRepository[]; version: number; onBack: () => void; filters?: IssueListFilters | undefined; onFiltersChange?: ((filters: IssueListFilters) => void) | undefined; submitVersion?: number | undefined }) {
  const imeForm = useImeSafeFormProps();
  const t = useWebT();
  const locale = useWebLocale();
  const issueWrite = useIssueWrite(port);
  const [ownFilters, setOwnFilters] = useState(DEFAULT_FILTERS);
  const filters = givenFilters ?? ownFilters;
  const { projectId, query, state, assigned } = filters;
  const change = (patch: Partial<IssueListFilters>) => (onFiltersChange ?? setOwnFilters)({ ...filters, ...patch });
  const project = projects.find((item) => item.id === projectId) ?? projects[0];
  const [labels, setLabels] = useState("");
  const [input, setInput] = useState<IssueSearchInput>({ state, query: query.trim(), labels: [], assignedToMe: assigned, page: 1 });
  const [items, setItems] = useState<IssueListItem[]>([]);
  const [next, setNext] = useState<{ page: number; offset?: number } | null>(null);
  const [incomplete, setIncomplete] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState(false);
  const [selected, setSelected] = useState<IssueRef | null>(null);
  const [retry, setRetry] = useState(0);
  const [recheckedIssue, setRecheckedIssue] = useState<IssueListItem | null>(null);
  const [recheckFailed, setRecheckFailed] = useState(false);
  const [createdIssue, setCreatedIssue] = useState<CreatedIssue | null>(null);
  const refreshIntent = useRef<{ projectId: string; repository: IssueRepository; attempt: ReturnType<typeof captureUnknownIssueCreate> } | null>(null);
  // The sidebar's choices apply as they are made, also over an open issue: the list they are about shows again.
  const [applied, setApplied] = useState({ projectId, state, assigned, submitVersion });
  if (onFiltersChange && (applied.projectId !== projectId || applied.state !== state || applied.assigned !== assigned || applied.submitVersion !== submitVersion)) {
    setApplied({ projectId, state, assigned, submitVersion });
    if (applied.projectId !== projectId) { setRecheckedIssue(null); setRecheckFailed(false); setCreatedIssue(null); }
    setSelected(null);
    setInput(({ offset: _offset, ...old }) => ({ ...old, state, assignedToMe: assigned, query: query.trim(), page: 1 }));
  }
  // Its search text applies too, once the person pauses.
  const [typedInput, setTypedInput] = useState<IssueSearchInput | null>(null);
  if (onFiltersChange && input.query !== query.trim()) {
    const { offset: _offset, ...old } = input;
    const typed = { ...old, query: query.trim(), page: 1 };
    setSelected(null);
    setNext(null);
    setInput(typed);
    setTypedInput(typed);
  }
  // ratchet-allow react-effect-hooks -- reads the chosen repository and drops obsolete search responses
  useEffect(() => {
    let cancelled = false;
    if (!project || !port.supportsIssueSearch?.() || !port.searchIssues) { setItems([]); return; }
    const { searchIssues } = port;
    const search = () => {
      setLoading(true); setError(false);
      const first = input.page === 1 && input.offset === undefined;
      const refresh = first && refreshIntent.current?.projectId === project.id ? refreshIntent.current : null;
      // A checkout's origin may have changed since its project identity was displayed.
      const verified = refresh?.attempt && port.issueWrite ? port.issueWrite({ cwd: project.workspaceRoot, issue: { host: refresh.repository.host, repository: refresh.repository.repository, number: 1 }, input: { kind: "capabilities" } }).then((result) => result.kind === "capabilities" && result.accountId === refresh.attempt?.accountId, () => false) : Promise.resolve(false);
      if (first) { setItems([]); setNext(null); }
      void searchIssues.call(port, { cwd: project.workspaceRoot, input }).then(async (page) => {
        if (cancelled) return;
        if (page.hasMore && page.nextPage === undefined) throw new Error("missing issue search continuation");
        const matchesRepository = await verified;
        if (cancelled) return;
        if (refresh?.attempt) {
          const result = matchesRepository ? await recheckIssueCreate(port, project.workspaceRoot, refresh.repository, refresh.attempt) : { kind: "unknown" as const };
          if (cancelled) return;
          if (result.kind === "unknown") setRecheckFailed(true);
          else {
            if (result.kind === "found") setRecheckedIssue(result.issue);
            clearRefreshedIssueCreate(refresh.repository, refresh.attempt);
          }
        }
        if (refreshIntent.current === refresh) refreshIntent.current = null;
        setItems((current) => first ? page.items : [...current, ...page.items.filter((item) => !current.some((old) => old.host === item.host && old.repository === item.repository && old.number === item.number))]);
        setNext(page.nextPage === undefined ? null : { page: page.nextPage, ...(page.nextOffset === undefined ? {} : { offset: page.nextOffset }) }); setIncomplete(page.incomplete);
      }).catch(() => { if (!cancelled) { if (refreshIntent.current === refresh) refreshIntent.current = null; setError(true); } }).finally(() => { if (!cancelled) setLoading(false); });
    };
    const pause = input === typedInput ? setTimeout(search, SEARCH_PAUSE_MS) : undefined;
    if (pause === undefined) search();
    return () => { cancelled = true; clearTimeout(pause); };
  }, [port, project?.id, project?.workspaceRoot, input, version, retry]);
  if (selected && project) return <V1IssueDetailSurface key={`${selected.host}/${selected.repository}#${selected.number}`} port={port} cwd={project.workspaceRoot} issue={selected} threadId={null} onBack={() => setSelected(null)} backLabel={t("pullRequestPanel.issuesBack")} />;
  const searchUnavailable = !project || !port.supportsIssueSearch?.() || !port.searchIssues;
  const fieldClass = "block h-7 rounded-md border border-input bg-background px-2 text-xs text-foreground";
  return <div data-issues-screen="" className="flex min-h-0 flex-1 flex-col overflow-hidden bg-background text-foreground">
    <ScrollArea className="min-h-0 flex-1">
    <WorkspacePageContainer width="expanded" className="min-h-full gap-4 pt-5 pb-10">
      <h2 className="sr-only">{t("pullRequestPanel.issues")}</h2>
      <div data-issues-toolbar-top="" className="flex min-h-7 flex-wrap items-center gap-2">
        <ForgeListViewSwitch view="issues" onChange={onBack} />
        <div className="ml-auto flex flex-wrap items-center justify-end gap-2">
          {issueWrite.shown && project ? <NewIssueButton key={project.id} place={project.workspaceRoot} online={issueWrite.online} repositories={repositories.filter((item) => item.cwd === project.workspaceRoot)} execute={issueExecutor(port)} inlineNotice={false} onCreated={(created) => { setCreatedIssue(created); setInput((old) => { const { offset: _offset, ...rest } = old; return { ...rest, page: 1 }; }); setRetry((value) => value + 1); }} /> : null}
          <Tooltip>
            <TooltipTrigger render={<Button size="icon-sm" variant="outline" aria-label={t("pullRequestPanel.issueRefreshList")} disabled={searchUnavailable || loading} onClick={() => { if (!project) return; const candidates = repositories.filter((item) => item.cwd === project.workspaceRoot); const repository = candidates.length === 1 ? candidates[0] : undefined; refreshIntent.current = repository ? { projectId: project.id, repository, attempt: captureUnknownIssueCreate(repository) } : null; setRecheckedIssue(null); setRecheckFailed(false); setCreatedIssue(null); setLabels(""); change({ query: "", state: "open", assigned: false }); setInput({ state: "open", query: "", labels: [], assignedToMe: false, page: 1 }); setRetry((value) => value + 1); }} />}>
              <RefreshIcon size="sm" refreshing={loading} />
            </TooltipTrigger>
            <TooltipPopup side="bottom">{t("pullRequestPanel.issueRefreshList")}</TooltipPopup>
          </Tooltip>
        </div>
      </div>
      {createdIssue ? <IssueCreatedNotice issue={createdIssue} /> : null}
      {recheckedIssue ? <p role="status" className="text-xs">{t("pullRequestPanel.issueCreated", { number: recheckedIssue.number })} <a className="underline" href={recheckedIssue.url} target="_blank" rel="noopener noreferrer">{t("pullRequestPanel.issueOpenCreated")}</a></p> : null}
      {recheckFailed ? <p role="alert" className="text-xs text-destructive">{t("pullRequestPanel.issueRecheckFailed")}</p> : null}
      <form {...imeForm} data-issues-filters="" className="flex flex-wrap items-end gap-2" onSubmit={(event) => { event.preventDefault(); setInput({ state, query: query.trim(), labels: labels.split(",").map((item) => item.trim()).filter(Boolean), assignedToMe: assigned, page: 1 }); }}>
        <label className="flex flex-col gap-1 text-xs text-muted-foreground">{t("pullRequestPanel.issuesRepository")}<select aria-label={t("pullRequestPanel.issuesRepository")} className={fieldClass} value={project?.id ?? ""} onChange={(event) => { change({ projectId: event.target.value }); setRecheckedIssue(null); setRecheckFailed(false); setCreatedIssue(null); setInput((old) => { const { offset: _offset, ...rest } = old; return { ...rest, page: 1 }; }); }}>{projects.map((item) => <option key={item.id} value={item.id}>{item.title}</option>)}</select></label>
        <label className="flex min-w-40 flex-1 flex-col gap-1 text-xs text-muted-foreground">{t("pullRequestPanel.issuesSearch")}<Input aria-label={t("pullRequestPanel.issuesSearch")} size="sm" value={query} maxLength={256} onChange={(event) => change({ query: event.target.value })} /></label>
        <label className="flex min-w-32 flex-col gap-1 text-xs text-muted-foreground">{t("pullRequestPanel.labels")}<Input aria-label={t("pullRequestPanel.labels")} size="sm" value={labels} onChange={(event) => setLabels(event.target.value)} /></label>
        <label className="flex flex-col gap-1 text-xs text-muted-foreground">{t("pulls.sidebar.statusHeading")}<select aria-label={t("pulls.sidebar.statusHeading")} className={fieldClass} value={state} onChange={(event) => change({ state: event.target.value === "closed" ? "closed" : "open" })}><option value="open">{t("pullRequestPanel.issuesOpen")}</option><option value="closed">{t("pullRequestPanel.issuesClosed")}</option></select></label>
        <label className="flex h-7 items-center gap-1.5 text-xs"><input type="checkbox" checked={assigned} onChange={(event) => change({ assigned: event.target.checked })} />{t("pullRequestPanel.issuesAssigned")}</label>
        <Button type="submit" size="sm" disabled={searchUnavailable || loading}>{t("pullRequestPanel.issuesSubmit")}</Button>
      </form>
      {searchUnavailable ? <p role="status" className="text-xs text-muted-foreground">{t("pullRequestPanel.issuesUnavailable")}</p> : <>
        {error ? <p role="alert" className="text-xs text-destructive">{t("pullRequestPanel.issuesUnavailable")} <Button size="xs" variant="outline" onClick={() => setRetry((n) => n + 1)}>{t("status.action.retry")}</Button></p> : null}
        {loading ? <p role="status" className="text-xs text-muted-foreground">{t("pullRequestPanel.working")}</p> : null}
        {incomplete ? <p role="status" className="text-xs text-muted-foreground">{t("pullRequestPanel.issuesIncomplete")}</p> : null}
        {!loading && !error && items.length === 0 ? <p className="text-xs text-muted-foreground">{t("pullRequestPanel.issuesEmpty")}</p> : null}
        <div className="divide-y divide-border rounded-sm border border-border">{items.map((item) => <button type="button" key={`${item.host}/${item.repository}#${item.number}`} onClick={() => setSelected({ host: item.host, repository: item.repository, number: item.number })} className="block w-full space-y-1 p-3 text-left hover:bg-muted/50"><span className="text-sm">#{item.number} {item.title}</span><div className="text-xs text-muted-foreground">{t(item.state === "open" ? "pullRequestPanel.issueOpen" : "pullRequestPanel.issueClosed")} · {item.commentCount} · {new Date(item.updatedAt).toLocaleDateString(uiTimeLocale(locale))}{item.assignees.length ? ` · ${item.assignees.map((actor) => `@${actor.login}`).join(", ")}` : ""}</div><div className="flex flex-wrap gap-1">{item.labels.map((label) => <PullRequestLabelChip key={label.name} label={label} />)}</div></button>)}</div>
        {next ? <Button size="sm" variant="outline" disabled={loading} onClick={() => setInput((old) => { const { offset: _offset, ...rest } = old; return { ...rest, page: next.page, ...(next.offset === undefined ? {} : { offset: next.offset }) }; })}>{t("pullRequestPanel.issuesLoadMore")}</Button> : null}
      </>}
    </WorkspacePageContainer>
    </ScrollArea>
  </div>;
}
