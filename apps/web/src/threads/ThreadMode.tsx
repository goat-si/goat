// Thread mode (T0 1N65-1, T1 1NEM-1, T4 1OXX-1). The boards were redrawn from GOAT v1 code
// (origin/dev 916b5ccc: Sidebar Activity view, ChatHeader, MessagesTimeline, TimelineWorkGroupRows, WorkLog,
// TurnFoldLabel, ChatComposer/ComposerSurface, QueuedRunsControl), so the generated parts carry v1's
// resolved look; this file maps GOAT 2 data onto them.
import { useEffect, useLayoutEffect, useRef, useState, type HTMLAttributes, type ReactNode } from "react";
import { ProviderGlyph } from "@goat2/provider-icons";
import * as P from "../paper/parts.tsx";
import { ThreadFrame } from "./ThreadFrame.tsx";
import { useClient, useHost, useHostContext, useThread, useThreadView } from "../host/HostProvider.tsx";
import { ProjectAvatar, ThreadTitlebarControls, V1Boundary, V1ThreadTimeline, useThreadSidebarWidth } from "@v1/surfaces";
import { useProviderEntries } from "../providers/context.tsx";
import type { ThreadCard } from "../host/wire.ts";
import type { TranscriptEntry, WorkStep } from "../host/store.ts";
import { plannedProps } from "../planned/Planned.tsx";
import type { UiState } from "../ui-state/uiState.ts";
import { replaceNextPlace } from "../ui-state/history.ts";
import { duration } from "../lib/format.ts";
import { useComposerDock } from "../requests/useDock.tsx";
import { DEFAULT_SELECTION, ModelChip, modelChangePending, useThreadModelChange, type Selection } from "../providers/ModelChip.tsx";

const btn = (label: string, onClick: () => void, extra: P.El = {}): P.El => ({
  role: "button", tabIndex: 0, "aria-label": label, onClick, onKeyDown: (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); onClick(); } }, ...extra,
});
const project = (c: ThreadCard) => c.projectId ?? c.engine.cwd.split("/").filter(Boolean).at(-1) ?? "";

/** The thread's provider mark (v1 SidebarThreadRow.tsx:1220 ProviderInstanceIcon; v1 :667 takes the running instance
 * before the selected model's, and engine.providerInstanceId is the instance the host runs). Before the host's provider
 * list arrives, a default instance id is its driver kind (codex, claudeAgent). */
function ThreadProviderIcon({ card, size, opacity }: { card: ThreadCard; size: number; opacity?: number }) {
  const entries = useProviderEntries();
  const instanceId = card.engine.providerInstanceId;
  const driver = entries?.find((e) => e.instanceId === instanceId)?.driver ?? instanceId;
  return <span data-provider-icon={driver} style={{ display: "inline-flex", flexShrink: 0, opacity }}><ProviderGlyph driver={driver} size={size} /></span>;
}

// Thread frame geometry (ThreadFrame.tsx): the rail is 44px, the title bar controls start after the traffic lights, and
// the sidebar column's width follows v1's rule (useThreadSidebarWidth: 256 by default, never narrower than that row).
const RAIL = 44;
const FRAME_WIDTH = 1440;
const TITLEBAR_LEFT = 91;

function useTicker(active: boolean) {
  const [, setN] = useState(0);
  useEffect(() => { if (!active) return; const t = setInterval(() => setN((n) => n + 1), 1000); return () => clearInterval(t); }, [active]);
}

export function ThreadMode({ ui, setUi, rail, lights, stamp, toggleSidebar }: {
  ui: UiState; setUi: (p: Partial<UiState> | ((s: UiState) => Partial<UiState>)) => void; rail: ReactNode; lights: ReactNode; stamp: ReactNode; toggleSidebar: () => void;
}) {
  const snap = useHost();
  const { now } = useHostContext();
  const cards = Object.values(snap.state.cards).filter((c) => c.kind !== "bot" && !c.archivedAt);
  const unread = (c: ThreadCard) => c.id !== ui.threadId && ui.readMarks[c.id] !== undefined && c.updatedAt > ui.readMarks[c.id]!;
  const priority = cards.filter((c) => c.status === "needs_you").sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
  const working = cards.filter((c) => (c.status === "running" || c.status === "queued") && c.id !== ui.threadId).sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
  const rest = cards.filter((c) => !priority.includes(c) && !working.includes(c)).sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
  const selected = ui.threadId ? snap.state.cards[ui.threadId] ?? null : null;
  // The bell's count (structure/71 §5, O-1..O-3): every item waiting on the person across all cards, bot threads and
  // archived threads included (structure/71: an archived thread's open item stays until closed): open asks (card.openAsks, engine and agent
  // requests) plus an unconfirmed message to resend (O-2, always the person's). O-1: a child's ask goes to its parent
  // first while the parent's wake is queued or running, and is not counted then. The host does not yet send per-item
  // routing (gap I-9), so the parent card's queued/running status stands in for "its wake is live". A card with
  // needsYou but no openAsks (older host) counts one.
  const needsYouCount = Object.values(snap.state.cards).reduce((n, c) => {
    const resend = c.needsYou?.kind === "resend" ? 1 : 0;
    const parent = c.parent ? snap.state.cards[c.parent.threadId] : undefined;
    if (parent && (parent.status === "running" || parent.status === "queued")) return n + resend;
    const asks = c.openAsks ?? (c.needsYou && c.needsYou.kind !== "resend" ? 1 : 0);
    return n + asks + resend;
  }, 0);
  const sidebarWidth = useThreadSidebarWidth({ insetLeft: TITLEBAR_LEFT - RAIL, availableWidth: FRAME_WIDTH - RAIL, bellCount: needsYouCount });
  const [workingOpen, setWorkingOpen] = useState(true);
  const open = (id: string) => setUi((s) => ({ threadId: id, readMarks: { ...s.readMarks, [id]: new Date().toISOString() } }));
  useTicker(working.length > 0);

  const status = (c: ThreadCard): ReactNode => {
    if (c.needsYou) {
      const k = c.needsYou.kind;
      return k === "question" || k === "signin" ? <P.TlsInput label={k === "signin" ? "Sign in" : "Input"} /> : <P.TlsApproval label={k === "decision" ? "Decision" : k === "resend" ? "Resend" : "Approval"} />;
    }
    if (c.status === "failed") return <P.TlsFailed />;
    if (unread(c)) return <P.TlsDot />;
    return null;
  };
  const row = (c: ThreadCard) => {
    // v1 SidebarThreadRow: ProviderInstanceIcon size-3.5 opacity-60.
    const props = { icon: <ThreadProviderIcon card={c} size={14} opacity={0.6} />, title: c.title, status: status(c), project: project(c), right: null,
      root: btn(c.title, () => open(c.id), { "data-thread-row": c.id, "aria-current": ui.threadId === c.id ? "page" : undefined }) };
    return ui.threadId === c.id ? <P.TlsRowSelected key={c.id} {...props} /> : <P.TlsRow key={c.id} {...props} />;
  };
  const sidebar = ui.sidebarOpen ? (
    <P.ThreadSidebarCol
      top={<>
        <div style={{ height: 40, flexShrink: 0 }} aria-hidden="true" />
        {(!snap.state.cardsCaughtUp || snap.fromCache) && <P.UpdatingLine text={snap.connection === "closed" ? "Not connected to GOAT host" : "Updating"} />}
      </>}
      search={<P.ThreadSidebarSearch search={plannedProps("search")} compose={btn("New thread", () => setUi({ threadId: null }), { title: "New thread" })} />}
      list={<P.ThreadList>
        {priority.length > 0 && <P.TlsSection label={`Priority (${priority.length})`} />}
        {priority.map(row)}
        {rest.length > 0 && <P.TlsSectionThreads label="Threads" />}
        {rest.map(row)}
        <P.TlsSpacer />
        {working.length > 0 && <P.TlsWorkingHeader count={working.length} root={btn(workingOpen ? "Collapse Working" : "Expand Working", () => setWorkingOpen((v) => !v), { "aria-expanded": workingOpen })} />}
        {workingOpen && working.map((c) => (
          <P.TlsWorkingRow key={c.id} avatar={<ProjectAvatar name={project(c)} />} title={c.title} time={duration(c.updatedAt, now().toISOString()).replace(/ \d+s$/, "")}
            root={btn(c.title, () => open(c.id), { "data-thread-row": c.id })} />
        ))}
      </P.ThreadList>}
    />
  ) : null;
  return (
    <ThreadFrame rail={rail} lights={lights} sidebar={sidebar} stamp={stamp} sidebarWidth={ui.sidebarOpen ? sidebarWidth.width : 0} headerInset={ui.sidebarOpen ? undefined : sidebarWidth.collapsedInset}
      toggle={<V1Boundary style={{ display: "contents", ["--workspace-topbar-height" as string]: "28px" }}>
        {sidebarWidth.probe}
        <ThreadTitlebarControls sidebarOpen={ui.sidebarOpen} onToggleSidebar={toggleSidebar} onOpenGoat={() => setUi({ mode: "bots", botId: "main" })}
          {...(ui.sidebarOpen ? { width: RAIL + sidebarWidth.width - TITLEBAR_LEFT - 12, bell: { count: needsYouCount, props: plannedProps("notifications") as HTMLAttributes<HTMLButtonElement> } } : {})} />
      </V1Boundary>}
      menu={plannedProps("thread-filters")} bottom={plannedProps("terminal-lens")} panel={plannedProps("multiplexer")}
      header={selected ? <P.ThreadHeader icon={<ProjectAvatar name={project(selected)} className="size-3.5" />} project={project(selected)} title={selected.title} /> : null}
      main={<ThreadColumn key={selected?.id ?? "new"} card={selected} onStarted={(id) => open(id)} />} />
  );
}

function stepRow(s: WorkStep) {
  const text = `${s.verb} ${s.detail}`.trim();
  if (s.verb === "Edited") {
    const m = /^\+(\d+) −(\d+)$/.exec(s.extra ?? "");
    return <P.TlRowEdited key={s.key} text={text} add={m ? `+${m[1]}` : ""} del={m ? `-${m[2]}` : ""} />;
  }
  if (s.extra === "failed") return <P.TlRowFailed key={s.key} text={`Failed ${s.detail}`} />;
  if (s.verb === "Explored" || s.verb === "Read" || s.verb === "Searched") return <P.TlRowExplored key={s.key} text={text} />;
  return <P.TlRowRan key={s.key} text={text} />;
}

export function WorkFold({ e, nowIso }: { e: Extract<TranscriptEntry, { kind: "work" }>; nowIso: string }) {
  const [open, setOpen] = useState(true);
  if (e.finishedAt === null) {
    const last = e.steps.at(-1);
    return <>
      <P.TlWorking label={`Working for ${duration(e.startedAt, nowIso)}`} />
      {e.steps.slice(0, -1).map(stepRow)}
      {last && <P.TlRowRunning text={`Running ${last.detail}`} />}
    </>;
  }
  const label = e.outcome === "interrupted" ? `You stopped after ${duration(e.startedAt, e.finishedAt)}` : `Worked for ${duration(e.startedAt, e.finishedAt)}`;
  return <>
    <P.TlFold label={label} open={open} root={btn(open ? "Collapse work" : "Expand work", () => setOpen((v) => !v), { "aria-expanded": open })} />
    {open && e.steps.map(stepRow)}
  </>;
}

function ThreadColumn({ card, onStarted }: { card: ThreadCard | null; onStarted: (id: string) => void }) {
  const client = useClient();
  const { now } = useHostContext();
  const thread = useThread(card?.id ?? null);
  const view = useThreadView(card?.id ?? null);
  const [draft, setDraft] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [editing, setEditing] = useState<string | null>(null);
  const [queueOpen, setQueueOpen] = useState(true);
  const running = thread.activeRunId !== null;
  useTicker(running);
  const scroller = useRef<HTMLDivElement>(null);
  const mounted = useRef(true);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  const snap = useHost();
  const outbox = card ? snap.outbox.filter((o) => o.target.threadId === card.id) : [];
  // New content at the end scrolls to the bottom; an older page prepended keeps the reader's place.
  const anchor = useRef<{ first: string | undefined; last: string | undefined; height: number }>({ first: undefined, last: undefined, height: 0 });
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el) return;
    // Keys follow what the v1 timeline draws: the log lines, and the streamed text (a growing answer stays in view).
    const first = view?.lines[0]?.seq.toString();
    const last = `${view?.lines.at(-1)?.seq ?? 0}:${Object.values(view?.streaming ?? {}).reduce((n, t) => n + t.length, 0)}`;
    const prev = anchor.current;
    if (last !== prev.last) el.scrollTop = el.scrollHeight;
    else if (first !== prev.first) el.scrollTop += el.scrollHeight - prev.height;
    anchor.current = { first, last, height: el.scrollHeight };
  });
  const run = async (body: Parameters<typeof client.command>[0]) => {
    setError(null);
    const r = await client.command(body);
    if (!r.ok) setError(r.error?.message ?? "The host did not take this.");
    return r;
  };
  const modelChange = useThreadModelChange(card?.id ?? null, card?.engine.modelSelection);
  const [newSelection, setNewSelection] = useState<Selection>(DEFAULT_SELECTION);
  const busy = useRef(false);
  const [submitting, setSubmitting] = useState(false);
  // Needs-you dock (structure/70): the thread's asks are answered in the composer's top drawer; v1's timeline keeps the record.
  const dock = useComposerDock({ threadId: card?.id ?? null, openRequests: card ? thread.openRequests : [], requestItems: thread.requestItems,
    hasOlder: thread.hasOlder, draft, setDraft, suspended: editing !== null });
  const submit = async () => {
    if (busy.current) return;
    // A question in the dock: Enter answers it (Next question / Submit). Editing a queued message never touches the dock.
    if (!editing && dock.active === "question") { await dock.beforeSend(); return; }
    const text = draft.trim();
    if (!text) return;
    // An open approval is declined only when the message really goes out (not while a model change is pending).
    if (!editing && card && modelChangePending(card.id)) return;
    if (!editing && !(await dock.beforeSend())) return;
    busy.current = true; setSubmitting(true);
    try { await submitText(text); } finally { busy.current = false; if (mounted.current) setSubmitting(false); }
  };
  const submitText = async (text: string) => {
    if (editing && card) {
      const r = await run({ type: "edit_queued", threadId: card.id, inputId: editing, text });
      if (r.ok) { setEditing(null); setDraft(""); }
      return;
    }
    if (card) {
      // While a model change is pending the message stays in the composer (sending would race the change).
      if (modelChangePending(card.id)) return;
      client.sendMessage({ threadId: card.id }, text, card.followUpMode === "steer" ? "steer" : "followup");
      setDraft((d) => (d.trim() === text ? "" : d));
      return;
    }
    const r = await run({ type: "start_thread", kind: "user", title: text.slice(0, 80), modelSelection: newSelection, runtimeMode: "full-access", text });
    // The person may have opened another thread while this one was being created.
    if (r.ok && r.value?.threadId && mounted.current) { setDraft(""); replaceNextPlace(); onStarted(r.value.threadId); }
  };
  const queued = card ? thread.queued : [];
  const banner = queued.length > 0 ? (
    <P.QueueBanner count={queued.length} header={btn(queueOpen ? "Collapse queued messages" : "Expand queued messages", () => setQueueOpen((v) => !v), { "aria-expanded": queueOpen })}
      rows={queueOpen ? queued.map((q, i) => (
        <P.QueueRow key={q.inputId} text={q.text} steerLabel={running ? "Steer" : i === 0 ? "Send now" : null}
          grip={{ "aria-label": "Reorder queued message (arrow keys)", tabIndex: 0, role: "button", onKeyDown: (e) => {
            const ids = queued.map((x) => x.inputId);
            const j = e.key === "ArrowUp" ? i - 1 : e.key === "ArrowDown" ? i + 1 : -1;
            if (j < 0 || j >= ids.length || !card) return;
            e.preventDefault(); [ids[i], ids[j]] = [ids[j]!, ids[i]!];
            void run({ type: "reorder_queued", threadId: card.id, inputIds: ids });
          } }}
          edit={btn("Edit queued message", () => { setEditing(q.inputId); setDraft(q.text); })}
          steer={running || i === 0
            ? btn(running ? "Steer now" : "Send now (the queue resumes from the first message)", () => card && void run(running ? { type: "promote_to_steer", threadId: card.id, inputId: q.inputId } : { type: "resume_queue", threadId: card.id }))
            : { "aria-hidden": true, "data-hidden": true }}
          remove={btn("Delete queued message", () => card && void run({ type: "cancel_queued", threadId: card.id, inputId: q.inputId }))} />
      )) : null} />
  ) : null;
  const canSend = draft.trim() !== "" && !submitting;
  const send = (
    <div {...(btn(editing ? "Save queued message" : running ? "Send (queues behind the running turn)" : "Send", () => void submit(), { "aria-disabled": !canSend }) as object)} data-send=""
      style={{ alignItems: "center", backgroundColor: canSend ? "#0D0D0D" : "#0D0D0D33", borderRadius: 9999, display: "flex", height: 28, justifyContent: "center", width: 28, flexShrink: 0 }}>
      <svg width="16" height="16" viewBox="0 0 24 24"><path d="M12 19V5M5 12l7-7 7 7" fill="none" stroke="#FFFFFF" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" /></svg>
    </div>
  );
  // While a turn runs, Stop stays; a draft (or a queued edit) also gets its own send/save button.
  const sendButton = running && card
    ? <div style={{ display: "flex", gap: 6, alignItems: "center" }}>{(draft.trim() !== "" || editing) && send}<P.ComposerStop button={btn("Stop", () => void run({ type: "stop_thread", threadId: card.id }))} /></div>
    : send;
  return (
    <P.ThreadMain
      timeline={<div ref={scroller} style={{ flex: 1, minHeight: 0, overflow: "auto" }}
        onScroll={(e) => { if (card && thread.hasOlder && e.currentTarget.scrollTop < 40) client.readOlder(card.id); }}>
        {card ? <P.Timeline root={{ "data-timeline": card.id }}>
          {thread.hasOlder && <div {...(btn("Load earlier messages", () => client.readOlder(card.id)) as object)} data-load-older=""
            style={{ color: "#5D5D5DD9", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12.5, padding: "0 0 12px", textAlign: "center" }}>Load earlier messages</div>}
          {view && <V1Boundary style={{ display: "contents" }}>
            <V1ThreadTimeline threadId={card.id} lines={view.lines} streaming={view.streaming} streamKinds={view.streamKinds} onOpenThread={onStarted}
              renderMessage={(m) => m.role === "user" ? <P.TlUser text={m.text} /> : <P.TlAnswer text={m.text} />} />
          </V1Boundary>}
          {outbox.map((o) => (
            <div key={o.clientRequestId} data-outbox={o.status}>
              <P.TlUser text={o.text} />
              <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: -12, paddingBottom: 12, color: "#5D5D5D", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12, lineHeight: "16px" }}>
                <span>{o.status === "unconfirmed" ? "Not confirmed" : o.status === "failed" ? "Not sent · " + (o.error ?? "") : snap.connection === "open" ? "Sent" : "Sent · starts when the host connects"}</span>
                {(o.status === "unconfirmed" || o.status === "failed") && <>
                  <span {...(btn("Resend", () => client.resend(o.clientRequestId)) as object)} style={{ textDecoration: "underline" }}>Resend</span>
                  <span {...(btn("Delete", () => client.discard(o.clientRequestId)) as object)} style={{ textDecoration: "underline" }}>Delete</span>
                </>}
              </div>
            </div>
          ))}
        </P.Timeline> : null}
      </div>}
      composer={<>
        {dock.error && <div role="alert" style={{ maxWidth: 672, margin: "0 auto 6px", padding: "0 48px", color: "#5D5D5D", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12 }}>{dock.error}</div>}
        {(error || editing) && <div role={error ? "alert" : undefined} style={{ maxWidth: 672, margin: "0 auto 6px", padding: "0 48px", color: "#5D5D5D", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12 }}>
          {error ?? <>Editing a queued message · <span {...(btn("Cancel editing", () => { setEditing(null); setDraft(""); }) as object)} style={{ textDecoration: "underline" }}>Cancel</span></>}
        </div>}
        <P.ThreadComposer banner={banner} drawer={dock.drawer}
          input={<textarea className="goat2-input" rows={2} value={draft} placeholder={dock.placeholder ?? "Ask anything. @ files, $ skills, / commands"} aria-label="Message" disabled={dock.inputDisabled}
            onChange={(e) => dock.onInput(e.target.value)} onKeyDown={(e) => { if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) { e.preventDefault(); void submit(); } }}
            style={{ color: "#0D0D0D", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 14, lineHeight: "22px" }} />}
          plus={plannedProps("attachments")} access={plannedProps("settings-accounts")} spinner={running ? <span data-spin="" style={{ display: "inline-flex" }}><P.ComposerSpinner /></span> : null}
          picker={<ModelChip selection={card ? modelChange.selection ?? DEFAULT_SELECTION : newSelection} onChange={card ? modelChange.change : setNewSelection} label={card?.title ?? "New thread"} error={modelChange.error} applying={card ? modelChange.applying : false} />} effort={plannedProps("runtime-picker-change")}
          send={dock.primary ?? sendButton} />
      </>}
    />
  );
}
