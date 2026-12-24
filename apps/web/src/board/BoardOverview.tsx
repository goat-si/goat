// The thread board (Cycle 06), the right panel's Board tab beside the thread's column (composer draft, scroll and canvas
// stay live next to it). Goal hero card with live summary pills, compact Needs-you strip, outcomes grid, active-first
// members card with Quick steer and live work, then the activity timeline. Routine progress events never reorder,
// expand or animate anything. Escape closes an open Quick steer popover; the tab's own close button and panel toggle
// close the board.
import "../i18n/groups/board.ts";
import "./board.css";
import { useState, useSyncExternalStore, type KeyboardEvent } from "react";
import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { MachineRef, BoardEvent, BoardMembership } from "@goat2/contracts-rs";
import { PlusIcon } from "../components/solar/index.tsx";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import { AttentionStrip, type AuthorDisplay, type AuthorPresence } from "./AttentionStrip.tsx";
import { BoardTimeline } from "./BoardTimeline.tsx";
import { LiveRescueMenu } from "./LiveRescueMenu.tsx";
import { OutcomeCard } from "./OutcomeCard.tsx";
import { QuickSteerPopover } from "./QuickSteerPopover.tsx";
import { boardHasMultipleHosts, eventChannel, projectChannelTabs, projectOutcomeSummaries, resolveMemberAlias, resolveMemberStatus, formatMemberFallback, resolveMemberCard, resolveMemberLabel, sortBoardMembers } from "./boardPresentation.ts";
import {
  actionableAttention,
  boardStoreOfThread,
  useBoard,
  useBoardAttention,
  useBoardSelector,
  useMemberCard,
  type BoardHostClient,
  type BoardStore,
} from "../features/board/index.ts";

/** Outcomes shown before "Show all outcomes". */
const OUTCOMES_SHOWN = 6;

export interface BoardOverviewProps {
  readonly client: BoardHostClient;
  readonly threadId: string;
  readonly machine?: MachineRef | null | undefined;
  /** The Board tab is showing (the panel is open on it). Hiding it marks the board seen and releases attention holds. */
  readonly visible: boolean;
  readonly onOpenThread: (key: string) => void;
}

function MemberRow({ client, machine, store, member, showHost, steering, onSteer, onOpenThread }: {
  readonly client: BoardHostClient;
  readonly store: BoardStore;
  readonly machine?: MachineRef | null | undefined;
  readonly member: BoardMembership;
  readonly showHost: boolean;
  readonly steering: boolean;
  readonly onSteer: (memberId: string | null) => void;
  readonly onOpenThread: (key: string) => void;
}) {
  const t = useWebT();
  const key = threadKey(member.threadKey, machine);
  const card = useMemberCard(client, key);
  const title = card?.title?.trim();
  const compact = formatMemberFallback(member.threadKey);
  const name = title || compact;
  const isFallbackId = !title && compact !== member.threadKey;
  const status = resolveMemberStatus(member, undefined, card);
  const alias = resolveMemberAlias(member);
  const isWorking = status === "working";
  const [trigger, setTrigger] = useState<HTMLButtonElement | null>(null);
  // Closing the popover (Escape, or after a send) puts focus back on its button, so the next Escape reaches the board.
  const closeSteer = () => {
    onSteer(null);
    trigger?.focus();
  };
  return (
    <li className="board-member" data-board-member={member.memberId} data-working={isWorking ? "true" : undefined}>
      <span
        className={isWorking ? "board-member__dot board-member__dot--live" : "board-member__dot"}
        aria-hidden="true"
      />
      <div className="board-member__details">
        <div className="board-meta">
          {alias ? <span className="board-chip">{alias}</span> : null}
          <span
            className={isFallbackId ? "board-member__name board-member__name--id" : "board-member__name"}
            data-raw-id={isFallbackId ? member.threadKey : undefined}
          >
            {name}
          </span>
          <span className={isWorking ? "board-member__live" : "board-member__role"} data-board-member-live={isWorking ? "" : undefined} data-board-status-label={status}>{t(`board.${status}`)}</span>
        </div>
        <div className="board-meta">
          {showHost && member.hostName ? <span className="board-chip">@{member.hostName}</span> : null}
          {member.channels?.map(name => <span className="board-chip" key={name}>#{name}</span>)}
          {member.lastReadSeq > 0 ? <span>r#{member.lastReadSeq}</span> : null}
        </div>
      </div>
      <span className="board-member__actions">
        {member.origin !== "owner" ? (
          <button
            ref={setTrigger}
            type="button"
            className="board-button board-button--quiet"
            data-board-steer-open={member.memberId}
            aria-expanded={steering}
            onClick={() => onSteer(steering ? null : member.memberId)}
          >
            {t("board.steer")}
          </button>
        ) : null}
        <LiveRescueMenu client={client} threadKey={key} title={name} onOpenThread={onOpenThread} />
      </span>
      {steering ? <QuickSteerPopover store={store} member={member} name={name} onClose={closeSteer} /> : null}
    </li>
  );
}

function PlanEditor({ store, readOnly }: { readonly store: BoardStore; readonly readOnly: boolean }) {
  const t = useWebT();
  const ime = useImeSafeFormProps();
  const plan = useBoardSelector(store, (snapshot) => snapshot.plan);
  const current = useBoardSelector(store, (snapshot) => snapshot.view.plan);
  const [reviewed, setReviewed] = useState<number>();
  const draft = plan.draft;
  const confirmed = current !== null && reviewed === current.revision;
  const disabled = readOnly || plan.saving || (plan.conflict && !confirmed);
  if (!draft) return null;
  const submit = (event: { preventDefault: () => void }) => {
    event.preventDefault();
    if (!disabled) void store.savePlan(reviewed);
  };
  const nextId = () => {
    const used = new Set(draft.outcomes.map((outcome) => outcome.id));
    let n = draft.outcomes.length + 1;
    while (used.has("out_" + n)) n += 1;
    return "out_" + n;
  };
  return (
    <form className="board-plan-editor" onSubmit={submit} {...ime} data-board-plan-editor="">
      {plan.conflict && current ? (
        <section className="board-section board-plan-review" data-board-plan-conflict="">
          <p className="board-note" role="alert">{t("board.conflict")}</p>
          <h4 className="board-section__title">{t("board.currentPlan")}</h4>
          {current.goal?.title ? <strong>{current.goal.title}</strong> : null}
          {current.goal?.line ? <p className="board-goal__line">{current.goal.line}</p> : null}
          {current.outcomes.length > 0 ? (
            <ol>{current.outcomes.map((outcome) => <li key={outcome.id}>{outcome.text}</li>)}</ol>
          ) : !current.goal ? <p className="board-note">{t("board.emptyPlan")}</p> : null}
          <label>
            <input
              type="checkbox"
              checked={confirmed}
              disabled={plan.saving}
              onChange={(event) => setReviewed(event.target.checked ? current.revision : undefined)}
            />
            {" "}{t("board.replacePlan")}
          </label>
        </section>
      ) : null}
      {plan.conflict && !current ? (
        <div className="board-note board-note--error" role="alert">
          <span>{t("board.loadFailed")}</span>
          <button type="button" className="board-button board-button--quiet" data-board-retry-plan="" onClick={() => store.retry()}>{t("board.retry")}</button>
        </div>
      ) : plan.error !== null ? <p className="board-note board-note--error" role="alert">{t("board.loadFailed")}</p> : null}
      <label className="board-field">
        <span className="board-field__label">{t("board.goalTitle")}</span>
        <input className="board-input" value={draft.goal.title} onChange={(event) => { const title = event.target.value; store.updatePlanDraft((d) => ({ ...d, goal: { ...d.goal, title } })); }} />
      </label>
      <label className="board-field">
        <span className="board-field__label">{t("board.goalLine")}</span>
        <input className="board-input" value={draft.goal.line} onChange={(event) => { const line = event.target.value; store.updatePlanDraft((d) => ({ ...d, goal: { ...d.goal, line } })); }} />
      </label>
      {draft.outcomes.map((outcome, index) => (
        <label key={outcome.id} className="board-field">
          <span className="board-field__label">{t("board.outcomeText")} {index + 1}</span>
          <input
            className="board-input"
            value={outcome.text}
            data-board-outcome-input={outcome.id}
            onChange={(event) => { const text = event.target.value; store.updatePlanDraft((d) => ({ ...d, outcomes: d.outcomes.map((o) => (o.id === outcome.id ? { ...o, text } : o)) })); }}
          />
        </label>
      ))}
      <div className="board-plan-editor__actions">
        <button type="button" className="board-button board-button--quiet" data-board-add-outcome="" onClick={() => { const id = nextId(); store.updatePlanDraft((d) => ({ ...d, outcomes: [...d.outcomes, { id, text: "" }] })); }}>
          <PlusIcon size={14} aria-hidden="true" />{t("board.addOutcome")}
        </button>
        <span className="board-plan-editor__spacer" />
        <button type="button" className="board-button board-button--quiet" disabled={plan.saving} onClick={() => store.cancelPlanEdit()}>{t("board.cancel")}</button>
        <button type="submit" className="board-button board-button--primary" data-board-plan-save="" disabled={disabled} aria-busy={plan.saving}>{t("board.save")}</button>
      </div>
    </form>
  );
}

function Overview({ client, machine, store, visible, onOpenThread }: Omit<BoardOverviewProps, "threadId"> & { readonly store: BoardStore }) {
  const t = useWebT();
  const snapshot = useBoard(store);
  const attention = useBoardAttention(store);
  const view = snapshot.view;
  // Subscribe only to a primitive fingerprint of board-member titles & active runs so Overview
  // re-renders when a member starts/finishes or gets titled without subscribing to the full cards map.
  useSyncExternalStore(
    cardsSubscribeOf(client),
    () => {
      const allCards = client.getSnapshot().state.cards;
      return view.members
        .map((member) => {
          const card = resolveMemberCard(allCards, threadKey(member.threadKey, machine));
          return `${member.memberId}:${card?.title ?? ""}:${card?.activeRunId ? "1" : "0"}`;
        })
        .join("|");
    },
    () => "",
  );
  const cards = client.getSnapshot().state.cards;
  // The read position is pinned when the board shows its events and never moves while it stays visible; it pins again
  // each time the board is shown after being hidden.
  const [frozenSeq, setFrozenSeq] = useState<number | null | undefined>(() => (view.status === "ready" ? store.entrySeq() : undefined));
  const [shown, setShown] = useState(visible);
  if (shown !== visible) {
    setShown(visible);
    if (visible) setFrozenSeq(view.status === "ready" ? store.entrySeq() : undefined);
  }
  if (frozenSeq === undefined && view.status === "ready") setFrozenSeq(store.entrySeq());
  const [allOutcomes, setAllOutcomes] = useState(false);
  const [channel, setChannel] = useState("all");
  const [timelineOpen, setTimelineOpen] = useState(true);
  const [highlight, setHighlight] = useState<number | null>(null);
  const [steering, setSteering] = useState<string | null>(null);
  const [root, setRoot] = useState<HTMLElement | null>(null);
  // Attached only while the Board tab shows: its cleanup runs in the commit that hides the board (panel closed, even
  // mid close animation, another tab chosen, the tab closed, another thread opened), which is when the old overlay's
  // close marked the board seen and released the attention it held.
  const [whileVisible] = useState(() => (element: HTMLElement | null) => {
    if (!element) return undefined;
    return () => {
      store.markSeen();
      store.releaseAttentionHolds();
    };
  });
  const readOnly = Boolean(view.summary?.readOnly || view.summary?.tombstoned);
  const plan = view.plan;
  const outcomes = plan?.outcomes ?? [];
  const shownOutcomes = allOutcomes ? outcomes : outcomes.slice(0, OUTCOMES_SHOWN);
  const editing = snapshot.plan.draft !== null;
  const roster = new Map(view.roster.map(row => [row.memberId, row]));
  const members = view.members.map(member => ({ ...member, ...roster.get(member.memberId) }));
  const sortedMembers = sortBoardMembers(members, cards, machine);
  const showHost = boardHasMultipleHosts(members, view.roster);
  const workingCount = members.filter(member => resolveMemberStatus(member, undefined, resolveMemberCard(cards, threadKey(member.threadKey, machine))) === "working").length;
  // Stale items (their authors left or finished) never count as needing the person.
  const actionable = actionableAttention(snapshot.attention);
  const summaries = projectOutcomeSummaries(shownOutcomes, view.events, actionable, members, cards, machine);
  const tabs = projectChannelTabs(view.channels, view.events, actionable, frozenSeq ?? null, t("board.all"));
  const selected = tabs.length > 2 && tabs.some(tab => tab.id === channel) ? channel : "all";
  const activeAttentionCount = attention.items.filter((item) => !item.held && !item.stale).length;
  const hasDangerAttention = attention.items.some((item) => !item.held && !item.stale && (item.reason === "emergency" || item.reason === "blocked"));

  // The empty board's Add outcome opens the editor with one empty outcome ready to type in, so one click is enough.
  const addFirstOutcome = () => {
    store.beginPlanEdit();
    store.updatePlanDraft((draft) => (draft.outcomes.length > 0 ? draft : { ...draft, outcomes: [{ id: "out_1", text: "" }] }));
    requestAnimationFrame(() => root?.querySelector<HTMLInputElement>("[data-board-outcome-input]")?.focus());
  };

  const memberDisplay = (memberId: string): AuthorDisplay => {
    // A member that left keeps its name: its thread title, then its alias.
    const member = view.members.find((candidate) => candidate.memberId === memberId)
      ?? view.formerMembers.find((candidate) => candidate.memberId === memberId);
    if (!member) {
      const compact = formatMemberFallback(memberId);
      return { label: compact, rawTitle: compact !== memberId ? memberId : undefined, isFallbackId: compact !== memberId };
    }
    return resolveMemberLabel(cards, member, machine);
  };
  const nameOf = (author: BoardEvent["author"]): AuthorDisplay =>
    author.kind === "person"
      ? { label: t("board.person") }
      : author.kind === "system"
        ? { label: t("board.system") }
        : memberDisplay(author.memberId);
  const presenceOf = (author: BoardEvent["author"]): AuthorPresence =>
    author.kind !== "member" ? "unknown"
      : view.members.some((member) => member.memberId === author.memberId) ? "active"
      : view.formerMembers.some((member) => member.memberId === author.memberId) ? "departed"
      : "unknown";
  const jump = (seq: number) => {
    const target = store.getSnapshot().view.events.find(event => event.seq === seq);
    if (selected !== "all" && target && eventChannel(target) !== selected) setChannel("all");
    setTimelineOpen(true);
    setHighlight(seq);
    // The row exists once the timeline renders open; scroll after this frame.
    requestAnimationFrame(() => root?.querySelector<HTMLElement>("[data-board-seq=\"" + seq + "\"]")?.scrollIntoView({ block: "center" }));
  };
  const onKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    if (isImeComposingEvent(event)) return;
    if (event.key !== "Escape" || event.defaultPrevented || steering === null) return;
    event.preventDefault();
    setSteering(null);
  };

  return (
    <section ref={setRoot} className="board-overview" aria-label={t("board.title")} data-board-overview={view.boardId} data-board-status={view.status} onKeyDown={onKeyDown}>
      <div ref={visible ? whileVisible : undefined} className="board-overview__body">
        {view.status === "loading" ? <p className="board-note" role="status" aria-busy="true">{t("board.loading")}</p> : null}
        {view.status === "missing" ? <p className="board-note" role="status" data-board-missing="">{t("board.noBoard")}</p> : null}
        {view.status === "error" || view.error === "not_available" || view.error === "remote_outdated" ? (
          <div className="board-note board-note--error" role="alert" data-board-error={view.error ?? ""}>
            <span>{view.error === "not_available" ? t("board.peerUnavailable") : view.error === "remote_outdated" ? t("board.peerOutdated") : t("board.loadFailed")}</span>
            <button type="button" className="board-button board-button--quiet" onClick={() => store.retry()}>{t("board.retry")}</button>
          </div>
        ) : null}
        {view.status === "ready" ? (
          <>
            {readOnly ? <p className="board-note" role="status" data-board-read-only="">{t("board.readOnly")}</p> : null}
            <section className="board-section board-goal-card" aria-label={t("board.goal")} data-board-goal="">
              <div className="board-section__head">
                <h3 className="board-goal-card__eyebrow">{t("board.goal")}</h3>
                {!readOnly && !editing && (plan?.goal || outcomes.length > 0) ? (
                  <button type="button" className="board-button board-button--quiet board-goal-card__edit" data-board-edit-plan="" onClick={() => store.beginPlanEdit()}>{t("board.editPlan")}</button>
                ) : null}
              </div>
              {plan?.goal && !editing ? (
                <div className="board-goal-card__copy">
                  <p className="board-goal__title">{plan.goal.title}</p>
                  {plan.goal.line ? <p className="board-goal__line">{plan.goal.line}</p> : null}
                </div>
              ) : null}
              {!plan?.goal && outcomes.length === 0 && !editing ? (
                <div className="board-empty" data-board-empty-plan="">
                  <p>{t("board.emptyPlan")}</p>
                  {!readOnly ? <button type="button" className="board-button" data-board-create-plan="" onClick={addFirstOutcome}><PlusIcon size={14} aria-hidden="true" />{t("board.addOutcome")}</button> : null}
                </div>
              ) : null}
              {editing ? <PlanEditor store={store} readOnly={readOnly} /> : null}
              {!editing && (view.members.length > 0 || outcomes.length > 0 || activeAttentionCount > 0) ? (
                <div className="board-summary-strip" data-board-summary-strip="">
                  {workingCount > 0 ? (
                    <span className="board-summary-chip" data-signal="needs">
                      <span className="board-dot board-dot--sm" data-signal="needs" aria-hidden="true" />
                      {t("board.runningSummary", { count: workingCount })}
                    </span>
                  ) : null}
                  {view.members.length > 0 ? (
                    <span className="board-summary-chip">{t("board.members", { count: view.members.length })}</span>
                  ) : null}
                  {outcomes.length > 0 ? (
                    <span className="board-summary-chip">{t("board.outcomes")} {outcomes.length}</span>
                  ) : null}
                  {activeAttentionCount > 0 ? (
                    <span className="board-summary-chip" data-signal={hasDangerAttention ? "danger" : "needs"}>
                      <span className="board-dot board-dot--sm" data-signal={hasDangerAttention ? "danger" : "needs"} aria-hidden="true" />
                      {t("board.attention")} {activeAttentionCount}
                    </span>
                  ) : null}
                </div>
              ) : null}
            </section>
            {tabs.length > 2 ? (
              <div role="tablist" aria-label={t("board.channels")} className="board-tabs" data-board-channel-tabs="">
                {tabs.map((tab, index) => (
                  <button type="button" key={tab.id} role="tab" aria-selected={tab.id === selected}
                    tabIndex={tab.id === selected ? 0 : -1} data-board-channel={tab.id}
                    onKeyDown={event => {
                      const next = event.key === "ArrowLeft" ? index - 1 : event.key === "ArrowRight" ? index + 1 :
                        event.key === "Home" ? 0 : event.key === "End" ? tabs.length - 1 : null;
                      if (next === null) return;
                      event.preventDefault();
                      const button = event.currentTarget.parentElement?.querySelectorAll("button")[(next + tabs.length) % tabs.length];
                      button?.focus();
                      button?.click();
                    }}
                    onClick={() => { setChannel(tab.id); setTimelineOpen(true); }}>
                    {tab.id === "all" ? t("board.all") : tab.label}
                    <span className="board-section__pill" data-signal={tab.attentionCount ? tab.hasDanger ? "danger" : "needs" : undefined}>{tab.eventCount}</span>
                  </button>
                ))}
              </div>
            ) : null}
            <AttentionStrip
              items={attention.items}
              held={attention.held}
              store={store}
              nameOf={nameOf}
              presenceOf={presenceOf}
              onJump={jump}
              onSteer={(memberId) => setSteering(memberId)}
              onResume={() => store.setHeld(false)}
              canResolve={store.resolveLock() === null}
              resolve={snapshot.resolve}
              onResolve={(items, which) => void store.resolveItems(items, which)}
            />
            {outcomes.length > 0 && !editing ? (
              <section className="board-section" aria-label={t("board.outcomes")} data-board-outcomes="">
                <div className="board-section__head">
                  <h3 className="board-section__title">
                    <span>{t("board.outcomes")}</span>
                    <span className="board-section__pill">{outcomes.length}</span>
                  </h3>
                  {outcomes.length > OUTCOMES_SHOWN ? (
                    <button type="button" className="board-button board-button--quiet" aria-expanded={allOutcomes} data-board-show-all="" onClick={() => setAllOutcomes(!allOutcomes)}>
                      {allOutcomes ? t("board.showLessAttention") : t("board.showAll")}
                    </button>
                  ) : null}
                </div>
                <ol className="board-outcomes">
                  {shownOutcomes.map((outcome, index) => {
                    const summary = summaries[index];
                    return summary && <OutcomeCard key={outcome.id} outcome={outcome} index={index} summary={summary} store={store} onJump={jump} />;
                  })}
                </ol>
              </section>
            ) : null}
            {sortedMembers.length > 0 ? (
              <section className="board-section" aria-label={t("board.members", { count: sortedMembers.length })} data-board-members="">
                <div className="board-section__head">
                  <h3 className="board-section__title">
                    <span>{t("board.members", { count: sortedMembers.length })}</span>
                    {workingCount > 0 ? <span className="board-section__pill" data-signal="needs">{t("board.runningSummary", { count: workingCount })}</span> : null}
                  </h3>
                </div>
                <ul className="board-members">
                  {sortedMembers.map((member) => (
                    <MemberRow
                      machine={machine}
                      key={member.memberId}
                      client={client}
                      store={store}
                      member={member}
                      showHost={showHost}
                      steering={steering === member.memberId}
                      onSteer={setSteering}
                      onOpenThread={onOpenThread}
                    />
                  ))}
                </ul>
              </section>
            ) : null}
            <BoardTimeline
              view={view}
              channel={selected}
              members={members}
              frozenSeq={frozenSeq ?? null}
              highlight={highlight}
              store={store}
              open={timelineOpen}
              onToggle={() => setTimelineOpen(!timelineOpen)}
              onJump={jump}
              nameOf={nameOf}
            />
          </>
        ) : null}
      </div>
    </section>
  );
}

export function BoardOverview({ client, machine, threadId, visible, onOpenThread }: BoardOverviewProps) {
  const store = boardStoreOfThread(client, threadId, null, machine);
  return store ? <Overview key={threadKey(threadId, machine)} machine={machine} client={client} store={store} visible={visible} onOpenThread={onOpenThread} /> : null;
}
