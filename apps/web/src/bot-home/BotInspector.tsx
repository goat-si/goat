// The bot inspector, the right panel of a bot chat (PRD v3 A1, A2, A4): the bot's face, name and role with Edit (Settings
// > Bots for this bot), and two real in-panel tabs. Home is one scroll: Suggested (at most two genuinely wired next
// connection steps, each hideable), Tasks (opening one peeks it here, with Open in Threads), Routines, Computers (the
// machines connected to GOAT, kept apart from this bot's own work) and Customize. Library lists the chat's files and
// is mounted only while its tab is open (D6). Every link out keeps this chat as the return target (the caller's job).
import { useId, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { useClient, useHostContext, useHostSelector, useThread } from "../host/HostProvider.tsx";
import { useHostCapability } from "../host/hostCapabilityHook.ts";
import { cardsSettled, workerThreads, type BotRowData } from "../host/store.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { duration } from "../lib/format.ts";
import * as P from "../paper/parts.tsx";
import { plannedProps } from "../planned/Planned.tsx";
import { EditChromeIcon, HomeTabIcon, LibraryTabIcon, RoutineSparkIcon, SlackBadgeIcon, SlidersChromeIcon } from "./BotChromeChips.tsx";
import { BotLibrary } from "./BotLibrary.tsx";
import { BotOverviewBody } from "./BotOverviewBody.tsx";
import { HostBotOverviewComputers } from "./BotOverviewComputers.tsx";
import { HostBotOverviewRoutines } from "./BotOverviewRoutines.tsx";
import { BotOverviewTasks } from "./BotOverviewTasks.tsx";
import { suggestions, type SuggestionId } from "./botSuggestions.ts";
import { useSlackHubState } from "./connectStatus.ts";
import { fillCopy } from "./copy.ts";
import { Face } from "./Face.tsx";
import { useBotSidebarCopy, type BotSidebarCopy } from "./sidebarCopy.ts";
import { taskListState } from "./taskListState.ts";
import "./botHome.css";

const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";

export type InspectorTab = "home" | "library";

export interface BotInspectorProps {
  readonly bot: BotRowData;
  readonly scene: string | null;
  readonly hiddenSuggestions: readonly string[];
  readonly onHideSuggestion: (id: SuggestionId) => void;
  /** Peeks a task in this panel (the peek has Open in Threads). */
  readonly onOpenTask: (threadId: string) => void;
  readonly onEdit: () => void;
  readonly onOpenMemory: () => void;
  readonly onOpenMachines: () => void;
  readonly onOpenRoutines: () => void;
  readonly onOpenChannels: () => void;
  readonly focusWorkNonce?: number | undefined;
}

function suggestionCopy(id: SuggestionId, copy: BotSidebarCopy): { readonly title: string; readonly body: string; readonly action: string } {
  switch (id) {
    case "connect-slack":
      return { title: copy.suggestSlackTitle, body: copy.suggestSlackBody, action: copy.suggestSlackAction };
    case "create-routine":
      return { title: copy.suggestRoutineTitle, body: copy.suggestRoutineBody, action: copy.suggestRoutineAction };
  }
}

function SuggestionIcon({ id }: { readonly id: SuggestionId }) {
  return (
    <span className="bh-icon-badge" data-suggestion-icon={id}>
      {id === "connect-slack" ? <SlackBadgeIcon size={16} /> : <RoutineSparkIcon size={16} />}
    </span>
  );
}

function Section({ title, children, data }: { readonly title: string; readonly children: ReactNode; readonly data: string }) {
  const titleId = useId();
  return (
    <section aria-labelledby={titleId} data-inspector-section={data} style={{ display: "flex", flexDirection: "column", gap: 6 }}>
      <h3 id={titleId} className="bh-section-title" style={{ alignItems: "center", display: "flex", height: 24 }}>{title}</h3>
      {children}
    </section>
  );
}

export function BotInspector({ bot, scene, hiddenSuggestions, onHideSuggestion, onOpenTask, onEdit, onOpenMemory, onOpenMachines, onOpenRoutines, onOpenChannels, focusWorkNonce = 0 }: BotInspectorProps) {
  const copy = useBotSidebarCopy();
  const ids = useId();
  const [tab, setTab] = useState<InspectorTab>("home");
  const [lastFocusWorkNonce, setLastFocusWorkNonce] = useState(focusWorkNonce);
  if (focusWorkNonce !== lastFocusWorkNonce) {
    setLastFocusWorkNonce(focusWorkNonce);
    if (tab !== "home") setTab("home");
  }
  const tabRefs = useRef<Record<InspectorTab, HTMLButtonElement | null>>({ home: null, library: null });
  const hostState = useHostSelector((s) => s.state, (a, b) => a.cards === b.cards);
  const listState = useHostSelector(
    (s) => taskListState({ connection: s.connection, everConnected: s.everConnected === true, fromCache: s.fromCache, settled: cardsSettled(s.state) }),
    Object.is,
  );
  const { now } = useHostContext();
  // goat2_p7_host_events S5: the work ledger's rows name queued, stalled and usage-limited work and deliverables; only
  // from a host that keeps the ledger (host_status.botWorkLedger, GOAT2_BOT_WATCHDOG).
  const ledgerOn = useHostCapability(useClient(), "botWorkLedger") === true;
  const work = useHostSelector((s) => s.state.botWork?.[bot.botId], Object.is);
  const parent = useThread(bot.threadId);
  const slack = useSlackHubState();
  const [routineCount, setRoutineCount] = useState<number | null>(null);
  // Suggested reads this bot's routine count only; another bot starts unknown until its own list answers.
  const [countedBot, setCountedBot] = useState(bot.threadId);
  if (countedBot !== bot.threadId) {
    setCountedBot(bot.threadId);
    setRoutineCount(null);
  }
  const workers = bot.card
    ? workerThreads(hostState, threadKey(bot.card.id, bot.card.machine))
    : bot.threadId
      ? workerThreads(hostState, bot.threadId)
      : [];
  const running = workers.filter((w) => w.status === "running").length;
  const childTimes = new Map<string, string>();
  for (const e of parent.entries) if (e.kind === "child" && e.reported) childTimes.set(e.childThreadId, duration(e.at, e.reported.at));
  const suggested = suggestions({ slack, routineCount, hidden: hiddenSuggestions });
  const runSuggestion: Readonly<Record<SuggestionId, () => void>> = {
    "connect-slack": onOpenChannels,
    "create-routine": onOpenRoutines,
  };
  const role = bot.purpose.trim() || (bot.role === "main" ? copy.roleMain : copy.roleMember);
  const tabs: ReadonlyArray<{ readonly id: InspectorTab; readonly label: string }> = [
    { id: "home", label: copy.tabHome },
    { id: "library", label: copy.tabLibrary },
  ];
  const onTabKey = (e: KeyboardEvent<HTMLButtonElement>) => {
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight" && e.key !== "Home" && e.key !== "End") return;
    e.preventDefault();
    const next: InspectorTab = e.key === "Home" ? "home" : e.key === "End" ? "library" : tab === "home" ? "library" : "home";
    setTab(next);
    tabRefs.current[next]?.focus();
  };
  const computersNote = running === 0
    ? fillCopy(copy.computersNoteIdle, { name: bot.name })
    : fillCopy(running === 1 ? copy.computersNoteBusyOne : copy.computersNoteBusyMany, { name: bot.name, count: running });

  return (
    <P.Panel>
      <div data-bot-inspector={bot.botId} className="bh-font" style={{ display: "contents" }}>
        <header style={{ alignItems: "center", display: "flex", gap: 12 }}>
          <span style={{ flexShrink: 0, height: 64, width: 64 }}><Face bot={bot} size={64} live /></span>
          <span style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 2, minWidth: 0 }}>
            <h2 style={{ color: INK, fontSize: 16, fontWeight: 600, lineHeight: "20px", margin: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{bot.name}</h2>
            <span data-inspector-role="" style={{ color: MUTED, fontSize: 12, lineHeight: "16px", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{role}</span>
          </span>
          <button type="button" className="bh-button" data-variant="outline" data-inspector-edit="" aria-label={fillCopy(copy.editLabel, { name: bot.name })} onClick={onEdit}>
            <EditChromeIcon size={13} />
            {copy.edit}
          </button>
        </header>
        <div role="tablist" aria-label={fillCopy(copy.tabsLabel, { name: bot.name })} className="bh-tabs">
          {tabs.map((t) => (
            <button
              key={t.id}
              ref={(el) => { tabRefs.current[t.id] = el; }}
              type="button"
              role="tab"
              id={ids + "tab-" + t.id}
              className="bh-tab"
              aria-selected={tab === t.id}
              aria-controls={ids + "panel-" + t.id}
              tabIndex={tab === t.id ? 0 : -1}
              data-inspector-tab={t.id}
              onClick={() => setTab(t.id)}
              onKeyDown={onTabKey}
            >
              {t.id === "home" ? <HomeTabIcon size={14} /> : <LibraryTabIcon size={14} />}
              {t.label}
            </button>
          ))}
        </div>
        {scene === "U8-1" && <P.AsleepCard wake={plannedProps("machines")} other={plannedProps("machines")} />}
        {tab === "home" ? (
          <div role="tabpanel" id={ids + "panel-home"} aria-labelledby={ids + "tab-home"} data-inspector-panel="home" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0 }}>
            <BotOverviewBody>
              {suggested.length > 0 ? (
                <Section title={copy.suggestedTitle} data="suggested">
                  {suggested.map((id) => {
                    const text = suggestionCopy(id, copy);
                    return (
                      <div key={id} className="bh-card" data-suggestion={id} style={{ display: "flex", flexDirection: "column", gap: 10, padding: "11px 12px" }}>
                        <div style={{ alignItems: "flex-start", display: "flex", gap: 10 }}>
                          <SuggestionIcon id={id} />
                          <span style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 2, minWidth: 0 }}>
                            <span style={{ color: INK, fontSize: 13, fontWeight: 600, lineHeight: "17px" }}>{text.title}</span>
                            <span className="bh-note">{text.body}</span>
                          </span>
                        </div>
                        <span style={{ display: "flex", gap: 6, justifyContent: "flex-end" }}>
                          <button type="button" className="bh-button" data-variant="quiet" data-suggestion-hide={id} aria-label={fillCopy(copy.hideLabel, { title: text.title })} onClick={() => onHideSuggestion(id)}>{copy.hide}</button>
                          <button type="button" className="bh-button" data-variant="outline" data-suggestion-action={id} onClick={runSuggestion[id]}>{text.action}</button>
                        </span>
                      </div>
                    );
                  })}
                </Section>
              ) : null}
              <div data-inspector-section="tasks" style={{ display: "flex", flexDirection: "column" }}>
                <BotOverviewTasks key={bot.botId} tasks={workers} work={ledgerOn ? work : undefined} childTimes={childTimes} now={now()} onOpenTask={onOpenTask} listState={listState} />
              </div>
              <HostBotOverviewRoutines botThreadId={bot.threadId} onOpenRoutines={onOpenRoutines} onRoutineCount={setRoutineCount} />
              <div data-inspector-section="computers" style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                <HostBotOverviewComputers onManageMachines={onOpenMachines} />
                <p data-computers-scope="" className="bh-note" style={{ margin: 0, paddingInline: 8 }}>{computersNote}</p>
              </div>
              <Section title={copy.customizeTitle} data="customize">
                <div className="bh-card" style={{ display: "flex", flexDirection: "column", gap: 10, padding: "11px 12px" }}>
                  <div style={{ alignItems: "flex-start", display: "flex", gap: 10 }}>
                    <span className="bh-icon-badge" data-chrome-icon="customize"><SlidersChromeIcon size={15} /></span>
                    <span className="bh-note" style={{ flex: "1 1 0%", minWidth: 0 }}>{copy.customizeBody}</span>
                  </div>
                  <div style={{ display: "flex", justifyContent: "flex-end" }}>
                    <button type="button" className="bh-button" data-variant="outline" data-inspector-customize="" onClick={onEdit}>{copy.customizeAction}</button>
                  </div>
                </div>
              </Section>
            </BotOverviewBody>
          </div>
        ) : (
          <div role="tabpanel" id={ids + "panel-library"} aria-labelledby={ids + "tab-library"} data-inspector-panel="library" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0 }}>
            <BotLibrary threadId={bot.threadId} botName={bot.name} onOpenMemory={onOpenMemory} />
          </div>
        )}
      </div>
    </P.Panel>
  );
}
