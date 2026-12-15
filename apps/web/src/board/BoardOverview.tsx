// The thread board (Cycle 06), shown over the thread's column while the column stays mounted underneath (composer
// draft, scroll and canvas kept). Goal, what needs the person, up to six outcomes (all on request), the members with
// Quick steer and live work, then the activity timeline. Routine progress events never reorder, expand or animate
// anything. Escape closes an open popover first, then the board, and focus goes back to the header entry.
import "../i18n/groups/board.ts";
import "./board.css";
import { useState, type KeyboardEvent } from "react";
import type { BoardEvent, BoardMembership } from "@goat2/contracts-rs";
import { PlusIcon, XIcon } from "../components/solar/index.tsx";
import { HintTooltip } from "../HintTooltip.tsx";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import { AttentionStrip } from "./AttentionStrip.tsx";
import { BoardTimeline } from "./BoardTimeline.tsx";
import { LiveRescueMenu } from "./LiveRescueMenu.tsx";
import { OutcomeCard } from "./OutcomeCard.tsx";
import { QuickSteerPopover } from "./QuickSteerPopover.tsx";
import { useMemberCard, type BoardHostClient, type BoardStore, boardStoreOfThread, useBoard, useBoardSelector, useBoardAttention } from "../features/board/index.ts";

/** Outcomes shown before "Show all outcomes". */
const OUTCOMES_SHOWN = 6;

export interface BoardOverviewProps {
  readonly client: BoardHostClient;
  readonly threadId: string;
  readonly onClose: () => void;
  readonly onOpenThread: (key: string) => void;
}

function MemberRow({ client, store, member, steering, onSteer, onOpenThread }: {
  readonly client: BoardHostClient;
  readonly store: BoardStore;
  readonly member: BoardMembership;
  readonly steering: boolean;
  readonly onSteer: (memberId: string | null) => void;
  readonly onOpenThread: (key: string) => void;
}) {
  const t = useWebT();
  const card = useMemberCard(client, member.threadKey);
  const name = card?.title || member.threadKey;
  const [trigger, setTrigger] = useState<HTMLButtonElement | null>(null);
  // Closing the popover (Escape, or after a send) puts focus back on its button, so the next Escape reaches the board.
  const closeSteer = () => {
    onSteer(null);
    trigger?.focus();
  };
  return (
    <li className="board-member" data-board-member={member.memberId}>
      <span className="board-member__name">{name}</span>
      {card?.activeRunId ? <span className="board-member__live" data-board-member-live="">{t("board.kind.progress")}</span> : null}
      <span className="board-member__actions">
        {member.origin !== "owner" ? (
          <button ref={setTrigger} type="button" className="board-button board-button--quiet" data-board-steer-open={member.memberId} aria-expanded={steering} onClick={() => onSteer(steering ? null : member.memberId)}>
            {t("board.steer")}
          </button>
        ) : null}
        <LiveRescueMenu client={client} threadKey={member.threadKey} title={name} onOpenThread={onOpenThread} />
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
            <input type="checkbox" checked={confirmed} disabled={plan.saving}
              onChange={(event) => setReviewed(event.target.checked ? current.revision : undefined)} />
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
          <input className="board-input" value={outcome.text} data-board-outcome-input={outcome.id}
            onChange={(event) => { const text = event.target.value; store.updatePlanDraft((d) => ({ ...d, outcomes: d.outcomes.map((o) => (o.id === outcome.id ? { ...o, text } : o)) })); }} />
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

function Overview({ client, store, onClose, onOpenThread }: Omit<BoardOverviewProps, "threadId"> & { readonly store: BoardStore }) {
  const t = useWebT();
  const snapshot = useBoard(store);
  const attention = useBoardAttention(store);
  const view = snapshot.view;
  // The read position is pinned once, when the board first shows its events, and never moves while it stays open.
  const [frozenSeq, setFrozenSeq] = useState<number | null | undefined>(() => (view.status === "ready" ? store.entrySeq() : undefined));
  if (frozenSeq === undefined && view.status === "ready") setFrozenSeq(store.entrySeq());
  const [allOutcomes, setAllOutcomes] = useState(false);
  const [timelineOpen, setTimelineOpen] = useState(true);
  const [highlight, setHighlight] = useState<number | null>(null);
  const [steering, setSteering] = useState<string | null>(null);
  const [root, setRoot] = useState<HTMLElement | null>(null);
  // The board takes focus when it opens, so Escape closes it without a click first.
  const attachRoot = (element: HTMLElement | null) => {
    if (element && element !== root) element.focus({ preventScroll: true });
    setRoot(element);
  };
  const readOnly = Boolean(view.summary?.readOnly || view.summary?.tombstoned);
  const plan = view.plan;
  const outcomes = plan?.outcomes ?? [];
  const shownOutcomes = allOutcomes ? outcomes : outcomes.slice(0, OUTCOMES_SHOWN);
  const editing = snapshot.plan.draft !== null;
  // The empty board's Add outcome opens the editor with one empty outcome ready to type in, so one click is enough.
  const addFirstOutcome = () => {
    store.beginPlanEdit();
    store.updatePlanDraft((draft) => (draft.outcomes.length > 0 ? draft : { ...draft, outcomes: [{ id: "out_1", text: "" }] }));
    requestAnimationFrame(() => root?.querySelector<HTMLInputElement>("[data-board-outcome-input]")?.focus());
  };

  const close = () => {
    store.markSeen();
    store.releaseAttentionHolds();
    onClose();
    // Focus goes back to the header entry that opened the board.
    requestAnimationFrame(() => document.querySelector<HTMLElement>("[data-header-actions] [data-board-entry]")?.focus());
  };
  const memberName = (memberId: string): string => {
    const member = view.members.find((candidate) => candidate.memberId === memberId);
    if (!member) return memberId;
    return client.getSnapshot().state.cards[member.threadKey]?.title || member.threadKey;
  };
  const nameOf = (author: BoardEvent["author"]): string =>
    author.kind === "person" ? t("board.person") : author.kind === "system" ? t("board.system") : memberName(author.memberId);
  const jump = (seq: number) => {
    setTimelineOpen(true);
    setHighlight(seq);
    // The row exists once the timeline renders open; scroll after this frame.
    requestAnimationFrame(() => root?.querySelector<HTMLElement>("[data-board-seq=\"" + seq + "\"]")?.scrollIntoView({ block: "center" }));
  };
  const onKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    if (isImeComposingEvent(event)) return;
    if (event.key !== "Escape" || event.defaultPrevented) return;
    event.preventDefault();
    if (steering !== null) { setSteering(null); return; }
    close();
  };

  return (
    <section ref={attachRoot} tabIndex={-1} className="board-overview" aria-label={t("board.title")} data-board-overview={view.boardId} data-board-status={view.status} onKeyDown={onKeyDown}>
      <header className="board-overview__header">
        <h2 className="board-overview__title">{t("board.title")}</h2>
        <span className="board-overview__spacer" />
        <HintTooltip label={t("board.close")}>
          <button type="button" className="board-icon-button" aria-label={t("board.close")} data-board-close="" onClick={close}><XIcon size={16} aria-hidden="true" /></button>
        </HintTooltip>
      </header>
      <div className="board-overview__body">
        {view.status === "loading" ? <p className="board-note" role="status" aria-busy="true">{t("board.loading")}</p> : null}
        {view.status === "missing" ? <p className="board-note" role="status" data-board-missing="">{t("board.noBoard")}</p> : null}
        {view.status === "error" ? (
          <div className="board-note board-note--error" role="alert" data-board-error={view.error ?? ""}>
            <span>{t("board.loadFailed")}</span>
            <button type="button" className="board-button board-button--quiet" onClick={() => store.retry()}>{t("board.retry")}</button>
          </div>
        ) : null}
        {view.status === "ready" ? (
          <>
            {readOnly ? <p className="board-note" role="status" data-board-read-only="">{t("board.readOnly")}</p> : null}
            <section className="board-section board-goal" aria-label={t("board.goal")} data-board-goal="">
              <div className="board-section__head">
                <h3 className="board-section__title">{t("board.goal")}</h3>
                {!readOnly && !editing && (plan?.goal || outcomes.length > 0) ? (
                  <button type="button" className="board-button board-button--quiet" data-board-edit-plan="" onClick={() => store.beginPlanEdit()}>{t("board.editPlan")}</button>
                ) : null}
              </div>
              {plan?.goal && !editing ? (
                <>
                  <p className="board-goal__title">{plan.goal.title}</p>
                  {plan.goal.line ? <p className="board-goal__line">{plan.goal.line}</p> : null}
                </>
              ) : null}
              {!plan?.goal && outcomes.length === 0 && !editing ? (
                <div className="board-empty" data-board-empty-plan="">
                  <p>{t("board.emptyPlan")}</p>
                  {!readOnly ? <button type="button" className="board-button" data-board-create-plan="" onClick={addFirstOutcome}><PlusIcon size={14} aria-hidden="true" />{t("board.addOutcome")}</button> : null}
                </div>
              ) : null}
              {editing ? <PlanEditor store={store} readOnly={readOnly} /> : null}
            </section>
            <AttentionStrip items={attention.items} held={attention.held} store={store} nameOf={nameOf} onJump={jump}
              onSteer={(memberId) => setSteering(memberId)} onResume={() => store.setHeld(false)} />
            {outcomes.length > 0 && !editing ? (
              <section className="board-section" aria-label={t("board.outcomes")} data-board-outcomes="">
                <h3 className="board-section__title">{t("board.outcomes")}<span className="board-section__count">{outcomes.length}</span></h3>
                <ol className="board-outcomes">
                  {shownOutcomes.map((outcome, index) => <OutcomeCard key={outcome.id} outcome={outcome} index={index} />)}
                </ol>
                {outcomes.length > OUTCOMES_SHOWN ? (
                  <button type="button" className="board-button board-button--quiet" aria-expanded={allOutcomes} data-board-show-all="" onClick={() => setAllOutcomes(!allOutcomes)}>{t("board.showAll")}</button>
                ) : null}
              </section>
            ) : null}
            {view.members.length > 0 ? (
              <section className="board-section" aria-label={t("board.members", { count: view.members.length })} data-board-members="">
                <h3 className="board-section__title">{t("board.members", { count: view.members.length })}</h3>
                <ul className="board-members">
                  {view.members.map((member) => (
                    <MemberRow key={member.memberId} client={client} store={store} member={member} steering={steering === member.memberId}
                      onSteer={setSteering} onOpenThread={(key) => { close(); onOpenThread(key); }} />
                  ))}
                </ul>
              </section>
            ) : null}
            <BoardTimeline view={view} frozenSeq={frozenSeq ?? null} highlight={highlight} store={store} open={timelineOpen}
              onToggle={() => setTimelineOpen(!timelineOpen)} onJump={jump} nameOf={nameOf} />
          </>
        ) : null}
      </div>
    </section>
  );
}

export function BoardOverview({ client, threadId, onClose, onOpenThread }: BoardOverviewProps) {
  const store = boardStoreOfThread(client, threadId);
  return store ? <Overview client={client} store={store} onClose={onClose} onOpenThread={onOpenThread} /> : null;
}


