// Settings > Bots > Tools (PRD part7/index done-condition 2, part7/lifecycle "profile fence"; host half goat2_p7_host_events
// S1): BotProfile.tools, the MCP servers and skills a bot may use, edited through update_bot. Lifted from GOAT 1
// apps/web/src/components/goatBot/GoatBotToolsField.tsx @ 916b5ccc1b2 (an "Allow all" switch per kind, one name per line
// otherwise, names trimmed and de-duplicated, its note) and shown, as GOAT 1 did behind capabilities.goatBotTools
// (GoatBotEditBotDialog.tsx:33), only when the host says it keeps tools (host_status.botTools): an older host would drop
// update_bot.tools and answer ok. Narrowing stops the bot's running work and, as in GOAT 1 (channelBotTools.ts:16-22), a
// bot with limits does not start work, so the card says both before the save.
import { useId, useState, type ReactNode } from "react";
import type { BotProfile, BotToolAllowlist, BotTools } from "@goat2/contracts-rs";
import { useClient } from "../../host/HostProvider.tsx";
import { useBotToolsSupported } from "../../host/botToolsCapability.ts";
import { useWebT } from "../../i18n/index.ts";
import { Button, INK, Toggle, text } from "../../providers/ui.tsx";
import { BotCard, FieldLabel, InlineError, Note, fieldStyle, useCardCommand } from "./ui.tsx";

/** v1 BotToolNameList (botProfile.ts:27-29); the host checks the same (goat2-host-core bot/tools.rs MAX_NAMES). */
export const TOOL_NAMES_MAX = 256;
export const TOOL_NAME_CHARS_MAX = 256;

type Kind = "mcpServers" | "skills";
const KINDS: readonly Kind[] = ["mcpServers", "skills"];
const ALL_TOOLS: BotTools = { mcpServers: "all", skills: "all" };

/** One kind as the person edits it: the switch, the text typed under it and the host value it started from. Only an
 * edited kind has a draft: the other follows the host, so a save never sends back another client's older value. */
interface KindDraft { readonly all: boolean; readonly text: string; readonly base: BotToolAllowlist }
type Draft = Readonly<Partial<Record<Kind, KindDraft | undefined>>>;

/** v1 ToolAllowlist onChange: one name per line, trimmed, empty lines dropped, each name once. */
export function toolNames(text: string): string[] {
  return [...new Set(text.split("\n").map((n) => n.trim()).filter(Boolean))];
}

const kindDraftOf = (list: BotToolAllowlist): KindDraft => ({ all: list === "all", text: list === "all" ? "" : list.join("\n"), base: list });
const listOf = (d: KindDraft): BotToolAllowlist => (d.all ? "all" : toolNames(d.text));

const sameList = (a: BotToolAllowlist, b: BotToolAllowlist) =>
  a === "all" || b === "all" ? a === b : a.length === b.length && a.every((n) => b.includes(n));

/** The kind's draft that still counts against the host's live value (the identity card's liveEdit rule): a real change
 * from where it started, or a change back while the host still shows that start. A change back after the host moved
 * follows the host. */
const liveKind = (d: KindDraft | undefined, live: BotToolAllowlist): KindDraft | undefined =>
  !d ? undefined : !sameList(listOf(d), d.base) || sameList(d.base, live) ? d : undefined;
export const sameTools = (a: BotTools, b: BotTools) => KINDS.every((k) => sameList(a[k], b[k]));
export const limited = (t: BotTools) => KINDS.some((k) => t[k] !== "all");

/** Whether `next` allows less than `saved` (the host's BotTools::narrowed): a kind goes from all to a list, or a list
 * loses a name. That is the change that stops the bot's running work. */
export function narrows(saved: BotTools, next: BotTools): boolean {
  return KINDS.some((k) => {
    const before = saved[k], after = next[k];
    if (after === "all") return false;
    if (before === "all") return true;
    return before.some((n) => !after.includes(n));
  });
}

export type ToolsProblem = "too_many" | "too_long";
export function toolsProblem(t: BotTools): ToolsProblem | null {
  for (const k of KINDS) {
    const list = t[k];
    if (list === "all") continue;
    if (list.length > TOOL_NAMES_MAX) return "too_many";
    if (list.some((n) => Array.from(n).length > TOOL_NAME_CHARS_MAX)) return "too_long";
  }
  return null;
}

export function ToolsCard({ bot, editable }: { bot: BotProfile; editable: boolean }): ReactNode {
  const tr = useWebT();
  const ids = useId();
  const client = useClient();
  const supported = useBotToolsSupported(client);
  const cmd = useCardCommand(bot.botId + ":tools");
  const saved = bot.tools ?? ALL_TOOLS;
  const [draft, setDraft] = useState<Draft>({});
  const live: Draft = { mcpServers: liveKind(draft.mcpServers, saved.mcpServers), skills: liveKind(draft.skills, saved.skills) };
  const shown: Readonly<Record<Kind, KindDraft>> = {
    mcpServers: live.mcpServers ?? kindDraftOf(saved.mcpServers),
    skills: live.skills ?? kindDraftOf(saved.skills),
  };
  const next: BotTools = { mcpServers: listOf(shown.mcpServers), skills: listOf(shown.skills) };
  const edited = KINDS.some((k) => live[k] !== undefined);
  const dirty = edited && !sameTools(next, saved);
  const problem = toolsProblem(next);
  const stops = dirty && narrows(saved, next);
  const title = tr("settings.bot.tools.title");

  if (supported !== true) {
    return (
      <BotCard title={title} data="tools">
        <Note>{supported === false
          ? tr("settings.bot.tools.unsupported", { name: bot.name })
          : tr("settings.bot.tools.connect", { name: bot.name })}</Note>
      </BotCard>
    );
  }

  const edit = (kind: Kind, patch: Partial<KindDraft>) => {
    setDraft({ ...live, [kind]: { ...shown[kind], ...patch } });
    cmd.setError(null);
  };
  const save = async () => {
    if (!dirty || problem || !editable || cmd.busy) return;
    const r = await cmd.run({ type: "update_bot", botId: bot.botId, tools: next });
    if (r?.ok) setDraft({});
  };
  const label = (kind: Kind) => kind === "mcpServers"
    ? { all: tr("settings.bot.tools.allowAllMcpServers"), list: tr("settings.bot.tools.allowedMcpServers") }
    : { all: tr("settings.bot.tools.allowAllSkills"), list: tr("settings.bot.tools.allowedSkills") };

  return (
    <BotCard title={title} data="tools" busy={cmd.busy} description={tr("settings.bot.tools.description")}
      footer={<>
        {problem ? <InlineError>{problem === "too_many"
          ? tr("settings.bot.tools.tooMany", { max: TOOL_NAMES_MAX })
          : tr("settings.bot.tools.tooLong", { max: TOOL_NAME_CHARS_MAX })}</InlineError>
          : cmd.error ? <InlineError>{cmd.error}</InlineError> : null}
        <Button onClick={() => { setDraft({}); cmd.setError(null); }} disabled={!edited || cmd.busy}>{tr("settings.bot.discard")}</Button>
        <Button primary onClick={() => void save()} disabled={!dirty || Boolean(problem) || !editable || cmd.busy}>{cmd.busy ? tr("settings.bot.saving") : tr("settings.bot.save")}</Button>
      </>}>
      {!dirty && limited(saved) ? <div data-tools-limited="" style={text(13, INK, 500)}>{tr("settings.bot.tools.limitedNote", { name: bot.name })}</div> : null}
      {KINDS.map((kind) => {
        const l = label(kind);
        return (
          <div key={kind} data-tools-kind={kind} style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            <div style={{ alignItems: "center", display: "flex", gap: 12, justifyContent: "space-between" }}>
              <span style={text(13, INK)}>{l.all}</span>
              <Toggle on={shown[kind].all} label={l.all} disabled={!editable || cmd.busy} onChange={(all) => edit(kind, { all })} />
            </div>
            {shown[kind].all ? null : (
              <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <FieldLabel htmlFor={ids + kind}>{l.list}</FieldLabel>
                <textarea id={ids + kind} aria-label={l.list} rows={3} value={shown[kind].text} readOnly={!editable || cmd.busy}
                  placeholder={tr("settings.bot.tools.placeholder")}
                  onChange={(e) => edit(kind, { text: e.target.value })} style={{ ...fieldStyle(!editable, true), minHeight: 72 }} />
              </div>
            )}
          </div>
        );
      })}
      {stops ? <div role="status" data-tools-stop-warning="" style={text(12, INK)}>{tr("settings.bot.tools.stopWarning", { name: bot.name })}</div> : null}
    </BotCard>
  );
}

