// Bot inspector > Library (PRD v3 A2): the selected bot's chat files as a real in-panel tab, with search, All | Media |
// Files and date groups. It lists only attachments in the log lines this client has loaded for the bot's conversation
// (ThreadView.lines) and says so when older lines are not loaded; it never scans folders or invents rows. Memory has
// its own entry here so the bot's markdown memory is never mistaken for a file. The parent mounts this only while the
// Library tab is open, so nothing is projected while Home shows (D6).
import { useId, useState } from "react";
import type { LogLine } from "@goat2/contracts-rs";
import { useHostContext, useHostSelector, useThreadView } from "../host/HostProvider.tsx";
import { shortTime } from "../lib/format.ts";
import { fillCopy } from "./copy.ts";
import { filterLibrary, formatBytes, groupLibrary, libraryItems, LIBRARY_GROUP_LIMIT, type LibraryFilter, type LibraryGroup, type LibraryItem } from "./libraryItems.ts";
import { useBotSidebarCopy, type BotSidebarCopy } from "./sidebarCopy.ts";
import "./botHome.css";

const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";

export interface BotLibraryViewProps {
  readonly botName: string;
  /** The bot conversation's loaded lines, or null while the view is not there yet. */
  readonly view: { readonly lines: readonly LogLine[]; readonly hasOlder: boolean; readonly caughtUp: boolean } | null;
  readonly online: boolean;
  readonly now: Date;
  readonly onOpenMemory: () => void;
}

const GROUP_LABEL: Readonly<Record<LibraryGroup, keyof BotSidebarCopy>> = { today: "libraryToday", week: "libraryThisWeek", older: "libraryOlder" };

function FileGlyph({ media }: { readonly media: boolean }) {
  return (
    <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
      {media ? (
        <>
          <rect x="3" y="3" width="18" height="18" rx="3" fill="none" stroke="currentColor" strokeWidth="1.8" />
          <circle cx="9" cy="9" r="2" fill="none" stroke="currentColor" strokeWidth="1.8" />
          <path d="m21 15-4.5-4.5L5 21" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinejoin="round" />
        </>
      ) : (
        <>
          <path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9Z" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinejoin="round" />
          <path d="M14 3v6h6" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinejoin="round" />
        </>
      )}
    </svg>
  );
}

function ItemRow({ item, botName, now, copy }: { readonly item: LibraryItem; readonly botName: string; readonly now: Date; readonly copy: BotSidebarCopy }) {
  const from = item.from === "you" ? copy.libraryFromYou : item.from === "bot" ? botName : copy.libraryFromOther;
  const meta = [item.kind === "media" ? copy.libraryImage : copy.libraryFile, formatBytes(item.sizeBytes), from, shortTime(item.at, now)].filter(Boolean).join(" · ");
  return (
    <li data-library-item={item.id} data-library-kind={item.kind} style={{ alignItems: "center", display: "flex", gap: 10, minHeight: 44, padding: "4px 2px" }}>
      <span className="bh-file-icon"><FileGlyph media={item.kind === "media"} /></span>
      <span style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0 }}>
        <span data-library-name="" style={{ color: INK, fontSize: 13, lineHeight: "16px", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{item.name}</span>
        <span style={{ color: MUTED, fontSize: 12, lineHeight: "16px", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{meta}</span>
      </span>
    </li>
  );
}

export function BotLibraryView({ botName, view, online, now, onOpenMemory }: BotLibraryViewProps) {
  const copy = useBotSidebarCopy();
  const ids = useId();
  const [filter, setFilter] = useState<LibraryFilter>("all");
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

  const pills: ReadonlyArray<{ readonly id: LibraryFilter; readonly label: string }> = [
    { id: "all", label: copy.libraryAll },
    { id: "media", label: copy.libraryMedia },
    { id: "files", label: copy.libraryFiles },
  ];
  return (
    <div data-bot-library="" className="bh-font" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 12, marginInline: -4, minHeight: 0, overflowY: "auto", paddingBottom: 4, paddingInline: 4 }}>
      <section aria-labelledby={ids + "memory"} data-library-memory="" className="bh-card" style={{ alignItems: "center", display: "flex", gap: 10, padding: "10px 10px 10px 12px" }}>
        <span style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 2, minWidth: 0 }}>
          <h3 id={ids + "memory"} className="bh-section-title">{copy.memoryTitle}</h3>
          <span className="bh-note">{fillCopy(copy.memoryBody, { name: botName })}</span>
        </span>
        <button type="button" className="bh-button" data-variant="outline" data-library-open-memory="" onClick={onOpenMemory}>{copy.memoryAction}</button>
      </section>
      <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
        <input type="search" className="bh-input" aria-label={copy.librarySearchLabel} placeholder={copy.librarySearch} value={query} onChange={(e) => setQuery(e.target.value)} data-library-search="" />
        <div role="group" aria-label={copy.libraryFilterLabel} style={{ display: "flex", gap: 6 }}>
          {pills.map((pill) => (
            <button key={pill.id} type="button" className="bh-pill" aria-pressed={filter === pill.id} data-library-filter={pill.id} onClick={() => setFilter(pill.id)}>{pill.label}</button>
          ))}
        </div>
      </div>
      {loading ? null : (
        <p role="note" data-library-scope={partial ? "partial" : "full"} className="bh-note" style={{ margin: 0 }}>
          {partial ? (replaying ? copy.libraryScopeReplaying : copy.libraryScopePartial) : copy.libraryScopeFull}
        </p>
      )}
      <div data-library-list="" style={{ display: "flex", flexDirection: "column", gap: 4 }}>{body}</div>
    </div>
  );
}

const NO_CONVERSATION = { lines: [], hasOlder: false, caughtUp: true } as const;

/** The Library tab on the live host: the bot conversation's loaded view, read only while this tab is mounted. */
export function BotLibrary({ threadId, botName, onOpenMemory }: { readonly threadId: string | null; readonly botName: string; readonly onOpenMemory: () => void }) {
  const loaded = useThreadView(threadId);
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
    />
  );
}
