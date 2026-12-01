// A bot's settings, Model row (board 1QYE-2): the bot's name and job, then the same model picker as the composer.
// The choice is sent with update_bot and applies to the bot's next turn (across any enabled provider, keeping history).
import type { ReactNode } from "react";
import { ModelChip, type Selection } from "./ModelChip.tsx";
import { FAINT, INK, MUTED, Row, Section, text } from "./ui.tsx";

export function BotSettingsMain({ name, purpose, selection, onChange, error, applying }: {
  name: string; purpose: string | null; selection: Selection; onChange: ((s: Selection) => void) | null; error: string | null; applying?: boolean;
}): ReactNode {
  return (
    <div data-bot-settings="" style={{ backgroundColor: "var(--goat2-canvas, #FFFFFF)", display: "flex", flex: "1 1 0%", justifyContent: "center", minWidth: 0, overflow: "auto" }}>
      <div style={{ display: "flex", flexDirection: "column", maxWidth: 680, paddingBlock: 28, paddingInline: 32, width: "100%", boxSizing: "border-box" }}>
        <h1 style={{ margin: 0, ...text(20, INK, 600) }}>{name}</h1>
        {purpose ? <div style={{ ...text(13, MUTED), marginTop: 4 }}>{purpose}</div> : null}
        <div style={{ marginTop: 12 }}>
          <Section title="Model">
            <Row label="Runs on">
              <ModelChip variant="field" selection={selection} onChange={onChange} label={name} error={error} {...(applying !== undefined ? { applying } : {})} locked={null} />
            </Row>
            <div style={text(12, FAINT)}>
              {onChange
                ? "New messages to this bot use this provider and model. Running work keeps its model, and conversation history stays intact."
                : `Connect to the host to change ${name}'s model.`}
            </div>
          </Section>
        </div>
      </div>
    </div>
  );
}

