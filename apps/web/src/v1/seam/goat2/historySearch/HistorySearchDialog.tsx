// W4-1 History search dialog: exact words in past messages, in this thread, its subtree (subagents, launched
// threads, forks), its project or everywhere. Mounted once in V1AppRootOverlay; opened from the command palette.
import type { ThreadSearchHit, ThreadSearchContextLine } from "@goat2/contracts-rs";
import { useNavigate } from "@tanstack/react-router";
import { useId, useRef, useState } from "react";
import { useHostSelector, useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { useWebT, type WebTranslationKey } from "../../../../i18n/index.ts";
import {
  Dialog,
  DialogDescription,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../../../components/ui/dialog";
import { Input } from "../../../components/ui/input";
import { Toggle, ToggleGroup } from "../../../components/ui/toggle-group";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { openThreadFindQueryForId } from "../timeline/openThreadFind.ts";
import {
  availableScopes,
  closeHistorySearch,
  defaultScope,
  HISTORY_SCOPES,
  historySearchInput,
  useHistorySearchTarget,
  type HistoryScope,
  type HistoryTarget,
} from "./historySearch.ts";

/** Wait after a keystroke before searching. */
const DEBOUNCE_MS = 160;

const SCOPE_LABEL: Record<HistoryScope, WebTranslationKey> = {
  thread: "search.history.scopeThread",
  subtree: "search.history.scopeSubtree",
  project: "search.history.scopeProject",
  all: "search.history.scopeAll",
};

interface Outcome {
  readonly status: "idle" | "searching" | "done" | "failed";
  readonly hits: ReadonlyArray<ThreadSearchHit>;
  readonly localOnly: boolean;
}

const IDLE: Outcome = { status: "idle", hits: [], localOnly: false };

export function HistorySearchDialogHost() {
  const target = useHistorySearchTarget();
  return target ? <HistorySearchDialog target={target} /> : null;
}

function HistorySearchDialog({ target }: { readonly target: HistoryTarget }) {
  const tr = useWebT();
  const client = useOptionalHostClient();
  const navigate = useNavigate();
  const inputId = useId();
  const threadId = target.threadId;
  const cardProject = useHostSelector(
    (s) => (threadId !== null ? (s.state.cards[threadId]?.projectId ?? null) : null),
    Object.is,
  );
  const resolved: HistoryTarget = { threadId, projectId: target.projectId ?? cardProject };
  const available = availableScopes(resolved);
  const [scope, setScope] = useState<HistoryScope>(() => defaultScope(resolved));
  const [query, setQuery] = useState("");
  const [outcome, setOutcome] = useState<Outcome>(IDLE);
  const sequence = useRef(0);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);

  function search(nextQuery: string, nextScope: HistoryScope) {
    if (timer.current !== null) clearTimeout(timer.current);
    const id = ++sequence.current;
    const input = historySearchInput(nextQuery, nextScope, resolved);
    if (input === null || client === null) {
      setOutcome(IDLE);
      return;
    }
    setOutcome((previous) => ({ ...previous, status: "searching" }));
    timer.current = setTimeout(() => {
      void client
        .searchThreads({ ...input, ...(input.projectIds ? { projectIds: [...input.projectIds] } : {}) })
        .then((answer) => {
          if (id !== sequence.current) return;
          setOutcome(
            answer.ok
              ? { status: "done", hits: answer.value.matches, localOnly: answer.value.localOnly === true }
              : { status: "failed", hits: [], localOnly: false },
          );
        })
        .catch(() => {
          if (id === sequence.current) setOutcome({ status: "failed", hits: [], localOnly: false });
        });
    }, DEBOUNCE_MS);
  }

  function open(hit: ThreadSearchHit) {
    closeHistorySearch();
    void navigate({
      to: "/" + encodeURIComponent(hit.host ?? GOAT2_ENVIRONMENT_ID) + "/" + encodeURIComponent(hit.threadId),
    });
    if (!hit.host) openThreadFindQueryForId(hit.threadId, query.trim());
  }

  return (
    <Dialog
      open
      onOpenChange={(next) => {
        if (!next) closeHistorySearch();
      }}
    >
      <DialogPopup data-history-search="" className="sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>{tr("search.history.title")}</DialogTitle>
          <DialogDescription>{tr("search.history.description")}</DialogDescription>
        </DialogHeader>
        <DialogPanel>
          <div className="flex flex-col gap-3">
            <Input
              nativeInput
              id={inputId}
              autoFocus
              data-history-search-input=""
              aria-label={tr("search.history.title")}
              placeholder={tr("search.history.placeholder")}
              value={query}
              onChange={(event) => {
                setQuery(event.target.value);
                search(event.target.value, scope);
              }}
            />
            <ToggleGroup
              aria-label={tr("search.history.scopeLabel")}
              variant="segmented"
              className="w-full"
              value={[scope]}
              onValueChange={(next) => {
                const picked = HISTORY_SCOPES.find((candidate) => candidate === next[0]);
                if (picked === undefined || !available.has(picked)) return;
                setScope(picked);
                search(query, picked);
              }}
            >
              {HISTORY_SCOPES.map((candidate) => (
                <Toggle
                  key={candidate}
                  value={candidate}
                  className="flex-1"
                  data-history-scope={candidate}
                  disabled={!available.has(candidate)}
                  title={available.has(candidate) ? undefined : tr(candidate === "project" ? "search.history.noProject" : "search.history.noThread")}
                >
                  {tr(SCOPE_LABEL[candidate])}
                </Toggle>
              ))}
            </ToggleGroup>
            <HistoryResults outcome={outcome} query={query} onOpen={open} />
          </div>
        </DialogPanel>
      </DialogPopup>
    </Dialog>
  );
}

function HistoryResults({
  outcome,
  query,
  onOpen,
}: {
  readonly outcome: Outcome;
  readonly query: string;
  readonly onOpen: (hit: ThreadSearchHit) => void;
}) {
  const tr = useWebT();
  if (Array.from(query.trim()).length < 2) {
    return <p className="text-muted-foreground text-xs">{tr("search.history.hint")}</p>;
  }
  if (outcome.status === "failed") {
    return (
      <p role="alert" className="text-xs text-destructive-foreground">
        {tr("search.history.failed")}
      </p>
    );
  }
  if (outcome.status !== "done") {
    return <p className="text-muted-foreground text-xs">{tr("search.history.searching")}</p>;
  }
  if (outcome.hits.length === 0) {
    return <p className="text-muted-foreground text-xs">{tr("search.history.empty")}</p>;
  }
  return (
    <div className="flex flex-col gap-1">
      {outcome.localOnly ? (
        <p className="text-muted-foreground text-xs">{tr("search.history.localOnly")}</p>
      ) : null}
      <ul className="-mx-2 flex max-h-96 flex-col overflow-y-auto" data-history-results="">
        {outcome.hits.map((hit) => (
          <li key={hit.threadId + ":" + (hit.messageId ?? "title") + ":" + (hit.runId ?? "")}>
            <button
              type="button"
              data-history-hit=""
              className="flex w-full flex-col gap-0.5 rounded-md px-2 py-1.5 text-start hover:bg-accent"
              onClick={() => onOpen(hit)}
            >
              <span className="flex items-baseline gap-2 text-muted-foreground text-xs">
                {hit.source === "title" ? null : <span className="min-w-0 truncate">{hit.title}</span>}
                <span className="shrink-0">{tr(sourceLabel(hit.source))}</span>
              </span>
              <ContextLines lines={hit.context?.before} />
              <span className="line-clamp-2 text-sm">{hit.snippet}</span>
              <ContextLines lines={hit.context?.after} />
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}

function ContextLines({ lines }: { readonly lines: ReadonlyArray<ThreadSearchContextLine> | undefined }) {
  if (!lines || lines.length === 0) return null;
  return (
    <>
      {lines.map((line) => (
        <span key={line.messageId} className="truncate text-muted-foreground text-xs">
          {line.text}
        </span>
      ))}
    </>
  );
}

function sourceLabel(source: ThreadSearchHit["source"]): WebTranslationKey {
  if (source === "user") return "search.history.sourceUser";
  if (source === "assistant") return "search.history.sourceAssistant";
  return "search.history.sourceTitle";
}
