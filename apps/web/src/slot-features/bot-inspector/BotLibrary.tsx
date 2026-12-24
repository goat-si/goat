// Bot inspector > Library (PRD v3 A2): the selected bot's chat files as a real in-panel tab, with search, All | Media |
// Files and date groups. It lists only attachments in the log lines this client has loaded for the bot's conversation
// (ThreadView.lines) and says so when older lines are not loaded; it never scans folders or invents rows. Memory has
// its own entry here so the bot's markdown memory is never mistaken for a file. The parent mounts this only while the
// Library tab is open, so nothing is projected while Home shows (D6).
import { useEffect, useId, useState } from "react";
import type { ArtifactRecord, LogLine, MachineRef } from "@goat2/contracts-rs";
import { confirmDialog } from "../../surfaces.ts";
import { useHostContext, useHostSelector, useOptionalHostClient, useThreadView } from "../../host/HostProvider.tsx";
import type { HostClient } from "../../host/client.ts";
import { threadKeyParts } from "../../host/threadIdentity.ts";
import { useWebT } from "../../i18n/index.ts";
import { ArtifactKindIcon } from "../../artifacts/ArtifactIcons.tsx";
import { ArtifactQuickActions } from "../../artifacts/ArtifactQuickActions.tsx";
import { matchesArtifactQuery } from "../../artifacts/artifactGroups.ts";
import { openInArtifacts } from "../../artifacts/navigation.ts";
import { useArtifactWindow, useArtifactsFeed } from "../../artifacts/useArtifacts.ts";
import { threadArtifactSource } from "../../host/artifacts.ts";
import { shortTime } from "../../lib/format.ts";
import { classifyLibraryFileType, LibraryFileIcon, MemoryBookIcon, SearchChromeIcon } from "../../bot-home/BotChromeChips.tsx";
import { fillCopy } from "../../bot-home/copy.ts";
import { filterLibrary, formatBytes, groupLibrary, libraryItems, LIBRARY_GROUP_LIMIT, type LibraryFilter, type LibraryGroup, type LibraryItem } from "./libraryItems.ts";
import { useBotSidebarCopy, type BotSidebarCopy } from "../../bot-home/sidebarCopy.ts";
import "../../bot-home/botHome.css";

const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";

interface LibraryArtifacts {
  readonly items: readonly ArtifactRecord[];
  /** More of them are still being read. */
  readonly loading: boolean;
  /** Reading stopped before the last one: why (null: no reason given), and how to go on. */
  readonly failed?: { readonly message: string | null; readonly retry: () => void } | null;
}

export interface BotLibraryViewProps {
  readonly botName: string;
  /** The bot conversation's loaded lines, or null while the view is not there yet. */
  readonly view: { readonly lines: readonly LogLine[]; readonly hasOlder: boolean; readonly caughtUp: boolean } | null;
  readonly online: boolean;
  readonly now: Date;
  readonly onOpenMemory: () => void;
  /** GOAT Artifacts P1-D: the bot conversation's artifacts; null when the host has none (no Artifacts tab). */
  readonly artifacts?: LibraryArtifacts | null | undefined;
  readonly onOpenArtifact?: ((artifact: ArtifactRecord) => void) | undefined;
  readonly artifactClient?: HostClient | null | undefined;
  readonly artifactMachine?: MachineRef | null | undefined;
}

type LibraryTab = LibraryFilter | "artifacts";

function ArtifactRows(props: LibraryArtifacts & { readonly query: string; readonly now: Date; readonly onOpen: (artifact: ArtifactRecord) => void; readonly client?: HostClient | null | undefined; readonly machine?: MachineRef | null | undefined }) {
  const t = useWebT();
  const shown = props.items.filter((a) => matchesArtifactQuery(a, props.query));
  if (props.failed) {
    return (
      <>
        {shown.length > 0 ? <ArtifactRows {...props} failed={null} /> : null}
        <div role="alert" data-library-artifacts-error="" className="bh-note" style={{ alignItems: "center", display: "flex", gap: 8, justifyContent: "space-between", padding: "6px 2px" }}>
          <span style={{ minWidth: 0, overflowWrap: "anywhere" }}>{props.failed.message ?? t("artifacts.list.unavailable")}</span>
          <button type="button" className="bh-button" data-variant="outline" data-library-artifacts-retry="" onClick={props.failed.retry} style={{ flexShrink: 0 }}>{t("artifacts.offline.retry")}</button>
        </div>
      </>
    );
  }
  // An empty list or search is only known to be empty once every page is here.
  if (props.loading && shown.length === 0) return <div role="status" data-library-state="loading" className="bh-note" style={{ padding: "6px 2px" }}>{t("artifacts.library.loading")}</div>;
  if (shown.length === 0) return <div data-library-state="empty" className="bh-note" style={{ padding: "6px 2px" }}>{props.items.length === 0 ? t("artifacts.library.empty") : t("artifacts.list.noMatch")}</div>;
  return (
    <ul style={{ listStyle: "none", margin: 0, padding: 0 }}>
      {shown.map((artifact) => (
        <li key={artifact.artifactId} className="artifact-list-select-row">
          <button type="button" className="bh-file-row" data-library-artifact={artifact.artifactId} onClick={() => props.onOpen(artifact)} style={{ background: "transparent", border: 0, cursor: "pointer", font: "inherit", textAlign: "left", width: "100%" }}>
            <span className="bh-file-icon"><ArtifactKindIcon kind={artifact.kind} size={15} /></span>
            <span style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 1, minWidth: 0 }}>
              <span style={{ color: INK, fontSize: 13, fontWeight: 500, lineHeight: "17px", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{artifact.title}</span>
              <span className="bh-tabular" style={{ color: MUTED, fontSize: 12, lineHeight: "16px" }}>{t("artifacts.viewer.version", { version: artifact.latestVersion })} · {shortTime(new Date(artifact.updatedAtMs).toISOString(), props.now)}</span>
            </span>
          </button>
          {props.client ? <ArtifactQuickActions client={props.client} artifact={artifact} machine={props.machine ?? null} confirmDelete={confirmDialog} /> : null}
        </li>
      ))}
    </ul>
  );
}

const GROUP_LABEL: Readonly<Record<LibraryGroup, keyof BotSidebarCopy>> = { today: "libraryToday", week: "libraryThisWeek", older: "libraryOlder" };

function ItemRow({ item, botName, now, copy }: { readonly item: LibraryItem; readonly botName: string; readonly now: Date; readonly copy: BotSidebarCopy }) {
  const from = item.from === "you" ? copy.libraryFromYou : item.from === "bot" ? botName : copy.libraryFromOther;
  const meta = [item.kind === "media" ? copy.libraryImage : copy.libraryFile, formatBytes(item.sizeBytes), from, shortTime(item.at, now)].filter(Boolean).join(" · ");
  const fileType = classifyLibraryFileType(item);
  return (
    <li data-library-item={item.id} data-library-kind={item.kind} className="bh-file-row">
      <span className="bh-file-icon" data-library-file-type={fileType}>
        <LibraryFileIcon fileType={fileType} size={15} />
      </span>
      <span style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 1, minWidth: 0 }}>
        <span data-library-name="" style={{ color: INK, fontSize: 13, fontWeight: 500, lineHeight: "17px", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{item.name}</span>
        <span className="bh-tabular" style={{ color: MUTED, fontSize: 12, lineHeight: "16px", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{meta}</span>
      </span>
    </li>
  );
}

export function BotLibraryView({ botName, view, online, now, onOpenMemory, artifacts = null, onOpenArtifact, artifactClient, artifactMachine }: BotLibraryViewProps) {
  const copy = useBotSidebarCopy();
  const t = useWebT();
  const ids = useId();
  const [tab, setFilter] = useState<LibraryTab>("all");
  const filter: LibraryFilter = tab === "artifacts" ? "all" : tab;
  const [query, setQuery] = useState("");
  const [openGroups, setOpenGroups] = useState<ReadonlySet<LibraryGroup>>(() => new Set());
  // A replay that has not caught up yet is partial: it never reads as an empty chat or as the whole chat.
  const replaying = view !== null && !view.caughtUp;
  const all = view === null ? [] : libraryItems(view.lines);
  const loading = view === null || (replaying && all.length === 0);
  const partial = view !== null && (view.hasOlder || replaying);
  const shown = filterLibrary(all, filter, query);
  const groups = groupLibrary(shown, now);

  let body;
  if (loading) {
    body = online
      ? <div role="status" aria-busy="true" data-library-state="loading" className="bh-note" style={{ padding: "6px 2px" }}>{copy.libraryLoading}</div>
      : <div role="status" data-library-state="offline" className="bh-note" style={{ padding: "6px 2px" }}>{copy.libraryOffline}</div>;
  } else if (all.length === 0) {
    body = (
      <div data-library-state="empty" style={{ display: "flex", flexDirection: "column", gap: 2, padding: "6px 2px" }}>
        <span style={{ color: INK, fontSize: 13, lineHeight: "16px" }}>{copy.libraryEmpty}</span>
        <span className="bh-note">{fillCopy(copy.libraryEmptyHint, { name: botName })}</span>
      </div>
    );
  } else if (shown.length === 0) {
    body = <div role="status" data-library-state="no-match" className="bh-note" style={{ padding: "6px 2px" }}>{copy.libraryNoMatch}</div>;
  } else {
    body = groups.map(({ group, items }) => {
      const open = openGroups.has(group);
      const visible = open ? items : items.slice(0, LIBRARY_GROUP_LIMIT);
      const hidden = items.length - visible.length;
      const titleId = ids + group;
      return (
        <section key={group} aria-labelledby={titleId} data-library-group={group} style={{ display: "flex", flexDirection: "column" }}>
          <h4 id={titleId} className="bh-section-title" style={{ color: MUTED, fontWeight: 500, padding: "6px 2px 2px" }}>{copy[GROUP_LABEL[group]]}</h4>
          <ul style={{ listStyle: "none", margin: 0, padding: 0 }}>
            {visible.map((item) => <ItemRow key={item.id} item={item} botName={botName} now={now} copy={copy} />)}
          </ul>
          {hidden > 0 ? (
            <button type="button" className="bh-button" data-variant="quiet" data-library-more={group} onClick={() => setOpenGroups((s) => new Set(s).add(group))} style={{ alignSelf: "flex-start" }}>
              {fillCopy(copy.libraryShowMore, { count: hidden })}
            </button>
          ) : null}
        </section>
      );
    });
  }

  const pills: ReadonlyArray<{ readonly id: LibraryTab; readonly label: string }> = [
    { id: "all", label: copy.libraryAll },
    { id: "media", label: copy.libraryMedia },
    { id: "files", label: copy.libraryFiles },
    ...(artifacts !== null ? [{ id: "artifacts" as const, label: t("artifacts.library.tab") }] : []),
  ];
  if (tab === "artifacts" && artifacts !== null) {
    body = <ArtifactRows {...artifacts} query={query} now={now} onOpen={(a) => onOpenArtifact?.(a)} client={artifactClient} machine={artifactMachine} />;
  }
  const showScope = tab !== "artifacts" && !loading;
  return (
    <div data-bot-library="" className="bh-font" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 12, marginInline: -4, minHeight: 0, overflowY: "auto", paddingBottom: 4, paddingInline: 4 }}>
      <section aria-labelledby={ids + "memory"} data-library-memory="" className="bh-memory-card">
        <div className="bh-memory-head">
          <span className="bh-memory-icon" data-chrome-icon="memory"><MemoryBookIcon size={16} /></span>
          <span style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 2, minWidth: 0 }}>
            <h3 id={ids + "memory"} className="bh-section-title">{copy.memoryTitle}</h3>
            <span className="bh-note">{fillCopy(copy.memoryBody, { name: botName })}</span>
          </span>
        </div>
        <div style={{ display: "flex", justifyContent: "flex-end" }}>
          <button type="button" className="bh-button" data-variant="outline" data-library-open-memory="" onClick={onOpenMemory}>{copy.memoryAction}</button>
        </div>
      </section>
      <hr className="bh-library-divider" />
      <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
        <div className="bh-search-field">
          <SearchChromeIcon size={14} />
          <input type="search" className="bh-input" aria-label={copy.librarySearchLabel} placeholder={copy.librarySearch} value={query} onChange={(e) => setQuery(e.target.value)} data-library-search="" />
        </div>
        <div role="group" aria-label={copy.libraryFilterLabel} className="goat2-segmented" data-fill="" data-library-segmented="true">
          {pills.map((pill) => (
            <button key={pill.id} type="button" className="goat2-segment" aria-pressed={tab === pill.id} data-library-filter={pill.id} onClick={() => setFilter(pill.id)}>{pill.label}</button>
          ))}
        </div>
      </div>
      {!showScope ? null : (
        <p role="note" data-library-scope={partial ? "partial" : "full"} className="bh-note" style={{ margin: 0 }}>
          {partial ? (replaying ? copy.libraryScopeReplaying : copy.libraryScopePartial) : copy.libraryScopeFull}
        </p>
      )}
      <div data-library-list="" style={{ display: "flex", flexDirection: "column", gap: 4 }}>{body}</div>
    </div>
  );
}

const NO_CONVERSATION = { lines: [], hasOlder: false, caughtUp: true } as const;

/**
 * All of one thread's artifacts. The tab lists and searches every one and has no control that asks for more, so it asks
 * for the next page itself, one after another, until the last one or a page that fails.
 */
function useThreadArtifacts(client: HostClient | null, machine: MachineRef | null, threadId: string | null): LibraryArtifacts {
  const { view, loadMore } = useArtifactWindow(client, machine, threadId === null ? null : threadArtifactSource(threadId));
  useEffect(() => {
    if (view.status === "ready" && view.hasMore && !view.reading && view.message === null) loadMore();
  }, [view, loadMore]);
  const failed = !view.reading && (view.status === "unavailable" || view.message !== null);
  return {
    items: view.artifacts,
    loading: threadId !== null && !failed && (view.status !== "ready" || view.hasMore),
    failed: failed ? { message: view.message, retry: loadMore } : null,
  };
}

/** The Library tab on the live host: the bot conversation's loaded view, read only while this tab is mounted. */
export function BotLibrary({
  threadId,
  machine = null,
  botName,
  onOpenMemory,
}: {
  readonly threadId: string | null;
  readonly machine?: MachineRef | null;
  readonly botName: string;
  readonly onOpenMemory: () => void;
}) {
  const loaded = useThreadView(threadId);
  const client = useOptionalHostClient();
  const feed = useArtifactsFeed(client);
  const rawThreadId = threadId === null ? null : (threadKeyParts(threadId)?.threadId ?? threadId);
  const listed = useThreadArtifacts(client, machine, rawThreadId);
  const artifacts = feed.known && feed.available ? listed : null;
  const online = useHostSelector((s) => s.connection === "open", Object.is);
  const { now } = useHostContext();
  // A bot with no conversation yet has no files: an empty, complete view, never a load that cannot finish.
  const view = threadId === null ? NO_CONVERSATION : loaded ? { lines: loaded.lines, hasOlder: loaded.hasOlder, caughtUp: loaded.caughtUp } : null;
  return (
    <BotLibraryView
      botName={botName}
      view={view}
      online={online}
      now={now()}
      onOpenMemory={onOpenMemory}
      artifacts={artifacts}
      artifactClient={client}
      artifactMachine={machine}
      onOpenArtifact={(artifact) => { openInArtifacts({ artifactId: artifact.artifactId, machine, title: artifact.title }); }}
    />
  );
}
