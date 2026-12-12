// Calm Dot-inspired seeded empty state for Web Bot Chat:
// - Strict UX-STATE-01 guard (`isBotChatEmpty`): hidden while loading, offline, connecting, or errored.
// - Centered 56px hero bot face (only place member bot color appears), 1-line greeting, and 4 role-aware (Main vs Member)
//   monochrome SVG starter chips that seed an empty draft without ever overwriting existing user text.
import type { ReactNode } from "react";
import type { BotRowData } from "../host/store.ts";
import { useWebT } from "../i18n/index.ts";
import { displayBotPurpose } from "./botPurpose.ts";
import { Face } from "./Face.tsx";
import { CodeTaskGlyph, DocumentGlyph, PlanGlyph, ResearchGlyph, RoutineGlyph } from "./BotSvgChips.tsx";
import { fillCopy, useBotHomeCopy } from "./copy.ts";
import "./botChatPolish.css";

export interface BotEmptyCheck {
  readonly hasThread: boolean;
  readonly caughtUp: boolean;
  readonly loadingOlder: boolean;
  readonly hasOlder: boolean;
  readonly subscriptionError: string | null;
  readonly hasVisibleActivity: boolean;
  readonly running: boolean;
  readonly starting: boolean;
  readonly outboxCount: number;
  readonly pendingCount: number;
  readonly openRequestCount: number;
  readonly connected: boolean;
  readonly everConnected: boolean;
  readonly threadEntryCount: number;
}

/** UX-STATE-01: only true when the host is connected and the bot chat is confirmed empty, never while loading or offline. */
export function isBotChatEmpty(state: BotEmptyCheck): boolean {
  if (!state.connected) return false;
  if (state.hasOlder || state.running || state.starting || state.outboxCount > 0 || state.pendingCount > 0 || state.openRequestCount > 0) {
    return false;
  }
  if (state.hasThread) {
    if (!state.caughtUp || state.loadingOlder || state.subscriptionError !== null) return false;
    return !state.hasVisibleActivity;
  }
  return state.threadEntryCount === 0;
}

/** Fills the composer draft only when empty so clicking a starter chip never overwrites existing user text. */
export function seedEmptyDraft(currentDraft: string, prompt: string): string {
  return currentDraft.trim().length === 0 ? prompt : currentDraft;
}

export type BotStarterId =
  | "summarize"
  | "plan"
  | "routine"
  | "code"
  | "member-task"
  | "member-status"
  | "member-routine"
  | "member-brief";

interface StarterChipSpec {
  readonly id: BotStarterId;
  readonly title: string;
  readonly hint: string;
  readonly prompt: string;
  readonly icon: ReactNode;
}

export interface BotEmptyStateProps {
  readonly bot: BotRowData;
  readonly disabled?: boolean;
  readonly hideStarters?: boolean;
  readonly onPickPrompt: (prompt: string) => void;
}

export function BotEmptyState({ bot, disabled = false, hideStarters = false, onPickPrompt }: BotEmptyStateProps) {
  const copy = useBotHomeCopy();
  const t = useWebT();
  const botName = bot.name.trim() || "GOAT";
  const purpose = displayBotPurpose(bot, t);
  const isMember = bot.role !== "main";

  const starters: readonly StarterChipSpec[] = isMember
    ? [
        {
          id: "member-task",
          title: copy.starterMemberTaskTitle,
          hint: copy.starterMemberTaskHint,
          prompt: fillCopy(copy.starterMemberTaskPrompt, { name: botName }),
          icon: <CodeTaskGlyph size={16} />,
        },
        {
          id: "member-status",
          title: copy.starterMemberStatusTitle,
          hint: copy.starterMemberStatusHint,
          prompt: copy.starterMemberStatusPrompt,
          icon: <ResearchGlyph size={16} />,
        },
        {
          id: "member-routine",
          title: copy.starterMemberRoutineTitle,
          hint: copy.starterMemberRoutineHint,
          prompt: copy.starterMemberRoutinePrompt,
          icon: <RoutineGlyph size={16} />,
        },
        {
          id: "member-brief",
          title: copy.starterMemberBriefTitle,
          hint: copy.starterMemberBriefHint,
          prompt: copy.starterMemberBriefPrompt,
          icon: <DocumentGlyph size={16} />,
        },
      ]
    : [
        {
          id: "summarize",
          title: copy.starterSummarizeTitle,
          hint: copy.starterSummarizeHint,
          prompt: copy.starterSummarizePrompt,
          icon: <ResearchGlyph size={16} />,
        },
        {
          id: "plan",
          title: copy.starterPlanTitle,
          hint: copy.starterPlanHint,
          prompt: copy.starterPlanPrompt,
          icon: <PlanGlyph size={16} />,
        },
        {
          id: "routine",
          title: copy.starterRoutineTitle,
          hint: copy.starterRoutineHint,
          prompt: copy.starterRoutinePrompt,
          icon: <RoutineGlyph size={16} />,
        },
        {
          id: "code",
          title: copy.starterCodeTitle,
          hint: copy.starterCodeHint,
          prompt: copy.starterCodePrompt,
          icon: <CodeTaskGlyph size={16} />,
        },
      ];

  return (
    <div className="bot-empty-state" data-bot-empty-state="" data-bot-role={isMember ? "member" : "main"}>
      <div className="bot-empty-inner">
        <div className="bot-empty-face" aria-hidden="true">
          <Face bot={bot} size={56} live place="header" />
        </div>
        <h2 className="bot-empty-greeting">{fillCopy(copy.emptyGreeting, { name: botName })}</h2>
        <p className="bot-empty-subtitle">{purpose || copy.emptySubtitle}</p>
        {!hideStarters ? (
          <div className="bot-starter-grid" role="group" aria-label={copy.emptyStartersLabel}>
            {starters.map((starter) => (
              <button
                key={starter.id}
                type="button"
                className="bot-starter-chip"
                data-bot-starter-chip={starter.id}
                disabled={disabled}
                onClick={() => onPickPrompt(starter.prompt)}
              >
                <span className="bot-starter-icon">{starter.icon}</span>
                <span className="bot-starter-copy">
                  <span className="bot-starter-title">{starter.title}</span>
                  <span className="bot-starter-hint">{starter.hint}</span>
                </span>
              </button>
            ))}
          </div>
        ) : null}
      </div>
    </div>
  );
}
