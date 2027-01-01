// Settings > Bots (S2e) building blocks: the inset card (neutral surface, full 1px border, no accent bars or
// gradients: dev-design FE-COLOR-RESTRAINT-01, FE-SIDE-ACCENT-01), inline errors, form fields and one command runner
// per bot and card, kept on the page, so each card is busy and fails on its own and a command still running when the
// person switches bots stays busy (and reports its outcome) when they come back.
import { createContext, useContext, useState, type CSSProperties, type ReactNode } from "react";
import { useClient } from "../../host/HostProvider.tsx";
import type { CommandBody, CommandResult } from "../../host/wire.ts";
import { FAINT, FONT, INK, MUTED, text } from "../../providers/ui.tsx";
import { HostErrorText } from "../../i18n/HostErrorText";
import { webT } from "../../i18n/index.ts";
import { CARD_SURFACE } from "../../cardSurface.ts";

export const BORDER = "var(--border-subtle, var(--goat2-border, #ECECEE))";
export const SURFACE = "var(--surface-well, var(--goat2-canvas, #FFFFFF))";
export const SUBTLE = "var(--surface-code-well, var(--goat2-surface-subtle, #F7F7F8))";
export const DANGER = "var(--goat2-danger-text, var(--goat2-danger, #B42318))";

export function BotCard({ title, description, busy = false, unsaved = false, children, footer, data, id }: {
  title: string; description?: ReactNode; busy?: boolean; unsaved?: boolean; children?: ReactNode; footer?: ReactNode; data?: string; id?: string;
}) {
  return (
    <section id={id} aria-label={title} aria-busy={busy ? "true" : undefined} data-bot-card={data ?? ""} data-settings-unsaved-draft={unsaved ? "true" : undefined}
      style={{ ...CARD_SURFACE, boxSizing: "border-box", display: "flex", flexDirection: "column", gap: 14, padding: "16px 20px" }}>
      <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
        <h2 style={{ margin: 0, ...text(14, INK, 600) }}>{title}</h2>
        {description ? <div style={text(12, MUTED)}>{description}</div> : null}
      </div>
      {children}
      {footer ? <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8, justifyContent: "flex-end" }}>{footer}</div> : null}
    </section>
  );
}

export function InlineError({ children }: { children: ReactNode }) {
  return (
    <div role="alert" style={{ ...text(12, DANGER), marginRight: "auto" }}>
      {typeof children === "string" ? <HostErrorText message={children} /> : children}
    </div>
  );
}

export function Note({ children }: { children: ReactNode }) {
  return <div style={text(12, FAINT)}>{children}</div>;
}

export function FieldLabel({ htmlFor, children }: { htmlFor: string; children: ReactNode }) {
  return <label htmlFor={htmlFor} style={text(12, MUTED, 500)}>{children}</label>;
}

export const fieldStyle = (readOnly: boolean, multiline = false): CSSProperties => ({
  backgroundColor: readOnly ? SUBTLE : SURFACE,
  border: "1px solid var(--goat2-border-strong, #DFDFDF)",
  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
  boxSizing: "border-box",
  color: INK,
  fontFamily: FONT,
  fontSize: 13,
  lineHeight: "18px",
  outline: "none",
  padding: multiline ? "8px 10px" : "0 10px",
  width: "100%",
  ...(multiline ? { minHeight: 160, resize: "vertical" } : { height: 34 }),
});

interface CardOp { readonly busy: boolean; readonly error: string | null }
const IDLE: CardOp = { busy: false, error: null };
interface CardCommands {
  readonly ops: Readonly<Record<string, CardOp>>;
  readonly run: (key: string, body: CommandBody, failure: string) => Promise<CommandResult | null>;
  readonly setError: (key: string, error: string | null) => void;
}
const CardCommandsContext = createContext<CardCommands | null>(null);

/** Holds every card's command state for the page (key: botId and card), outliving the cards across bot switches. */
export function CardCommandsProvider({ children }: { children: ReactNode }) {
  const client = useClient();
  const [ops, setOps] = useState<Readonly<Record<string, CardOp>>>({});
  const set = (key: string, op: CardOp) => setOps((all) => ({ ...all, [key]: op }));
  const run = async (key: string, body: CommandBody, failure: string): Promise<CommandResult | null> => {
    set(key, { busy: true, error: null });
    try {
      const r = await client.command(body);
      set(key, { busy: false, error: r.ok ? null : r.error?.message ?? failure });
      return r;
    } catch (e) {
      set(key, { busy: false, error: e instanceof Error && e.message ? e.message : failure });
      return null;
    }
  };
  const setError = (key: string, error: string | null) => setOps((all) => ({ ...all, [key]: { ...(all[key] ?? IDLE), error } }));
  return <CardCommandsContext.Provider value={{ ops, run, setError }}>{children}</CardCommandsContext.Provider>;
}

/** One card's command (key: botId and card): its own busy flag and error, so a save in one card never blocks or
 * overwrites another. */
export function useCardCommand(key: string) {
  const ctx = useContext(CardCommandsContext);
  if (!ctx) throw new Error("useCardCommand needs a CardCommandsProvider (Settings > Bots page).");
  const op = ctx.ops[key] ?? IDLE;
  return {
    busy: op.busy,
    error: op.error,
    run: (body: CommandBody, failure = webT("settings.bot.commandFailed")) => ctx.run(key, body, failure),
    setError: (error: string | null) => ctx.setError(key, error),
  };
}
