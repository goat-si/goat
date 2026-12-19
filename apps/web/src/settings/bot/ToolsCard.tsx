// Settings > Bots > Tools (PRD part7/index done-condition 2, part7/lifecycle "profile fence"; host half goat2_p7_host_events
// S1): BotProfile.tools, the MCP servers and skills a bot may use, edited through update_bot. Lifted from GOAT 1
// apps/web/src/components/goatBot/GoatBotToolsField.tsx @ 916b5ccc1b2 (an "Allow all" switch per kind, one name per line
// otherwise, names trimmed and de-duplicated, its note) and shown, as GOAT 1 did behind capabilities.goatBotTools
// (GoatBotEditBotDialog.tsx:33), only when the host says it keeps tools (host_status.botTools): an older host would drop
// update_bot.tools and answer ok. Narrowing stops the bot's running work and, as in GOAT 1 (channelBotTools.ts:16-22), a
// bot with limits does not start work, so the card says both before the save.
import { useId, useState, type KeyboardEvent, type ReactNode } from "react";
import { GOAT_SKILL_NAME_PREFIX } from "@goat2/contracts";
import type {
  BotConnectorBindings,
  BotConnectorGrant,
  BotProfile,
  BotToolAllowlist,
  BotToolDenyList,
  BotTools,
  ConnectorAccessLevel,
} from "@goat2/contracts-rs";
import { useClient } from "../../host/HostProvider.tsx";
import { useBotToolsSupported } from "../../host/botToolsCapability.ts";
import { useHostCapability } from "../../host/hostCapabilityHook.ts";
import { useWebT } from "../../i18n/index.ts";
import { Button, INK, LINE, MUTED, Toggle, text } from "../../providers/ui.tsx";
import { ConnectorBrandChip } from "../connectors/ConnectorBrandChip.tsx";
import { useConnectorsSnapshot } from "../connectors/connectorsStore.ts";
import { BotCard, FieldLabel, InlineError, Note, fieldStyle, useCardCommand } from "./ui.tsx";

/** v1 BotToolNameList (botProfile.ts:27-29); the host checks the same (goat2-host-core bot/tools.rs MAX_NAMES). */
export const TOOL_NAMES_MAX = 256;
export const TOOL_NAME_CHARS_MAX = 256;

type Kind = "mcpServers" | "skills";
const KINDS: readonly Kind[] = ["mcpServers", "skills"];
const ALL_TOOLS: BotTools = { mcpServers: "all", skills: "all" };

/** One kind as the person edits it: the switch, whether the names are kept out (B-14, skills only), the text typed
 * under it and the host value it started from. Only an edited kind has a draft: the other follows the host, so a save
 * never sends back another client's older value. */
interface KindDraft { readonly all: boolean; readonly except: boolean; readonly text: string; readonly base: BotToolAllowlist }
type Draft = Readonly<Partial<Record<Kind, KindDraft | undefined>>>;

/** v1 ToolAllowlist onChange: one name per line, trimmed, empty lines dropped, each name once. */
export function toolNames(text: string): string[] {
  return [...new Set(text.split("\n").map((n) => n.trim()).filter(Boolean))];
}

/** `{"except": [...]}`: every tool but the named ones (B-14). */
const isExcept = (list: BotToolAllowlist): list is BotToolDenyList => typeof list === "object" && !Array.isArray(list);
const namesOf = (list: BotToolAllowlist): readonly string[] => (list === "all" ? [] : isExcept(list) ? list.except : list);
const kindDraftOf = (list: BotToolAllowlist): KindDraft =>
  ({ all: list === "all", except: isExcept(list), text: namesOf(list).join("\n"), base: list });
const listOf = (d: KindDraft): BotToolAllowlist => (d.all ? "all" : d.except ? { except: toolNames(d.text) } : toolNames(d.text));

const sameNames = (a: readonly string[], b: readonly string[]) => a.length === b.length && a.every((n) => b.includes(n));
const sameList = (a: BotToolAllowlist, b: BotToolAllowlist) =>
  a === "all" || b === "all" ? a === b : isExcept(a) === isExcept(b) && sameNames(namesOf(a), namesOf(b));
/** Every tool allowed: `all`, or an except list naming none (the host's BotToolAllowlist::is_all). */
const allowsAll = (list: BotToolAllowlist) => list === "all" || (isExcept(list) && list.except.length === 0);
const allows = (list: BotToolAllowlist, name: string) =>
  list === "all" ? true : isExcept(list) ? !list.except.includes(name) : list.includes(name);

/** The kind's draft that still counts against the host's live value (the identity card's liveEdit rule): a real change
 * from where it started, or a change back while the host still shows that start. A change back after the host moved
 * follows the host. */
const liveKind = (d: KindDraft | undefined, live: BotToolAllowlist): KindDraft | undefined =>
  !d ? undefined : !sameList(listOf(d), d.base) || sameList(d.base, live) ? d : undefined;
export const sameTools = (a: BotTools, b: BotTools) => KINDS.every((k) => sameList(a[k], b[k]));
export const limited = (t: BotTools) => KINDS.some((k) => !allowsAll(t[k]));

/** The host's narrows_skills (B-14): a GOAT global skill is one skill under `name` and `goat:name`, so each name a list
 * holds stands for the workspace skill of that name and the GOAT one; `after` narrows when it drops one `before` kept. */
function skillsNarrow(before: BotToolAllowlist, after: BotToolAllowlist): boolean {
  const keeps = (list: BotToolAllowlist, spellings: readonly string[]) =>
    list === "all" ? true : isExcept(list) ? !spellings.some((s) => list.except.includes(s)) : spellings.some((s) => list.includes(s));
  return [...namesOf(before), ...namesOf(after)].some((name) => {
    const base = name.startsWith(GOAT_SKILL_NAME_PREFIX) ? name.slice(GOAT_SKILL_NAME_PREFIX.length) : name;
    return [[base, GOAT_SKILL_NAME_PREFIX + base], [base]].some((s) => keeps(before, s) && !keeps(after, s));
  });
}

/** Whether `next` allows less than `saved` (the host's BotTools::narrowed): a kind goes from all to a list, a list
 * loses a name, an open list keeps out a new one, or an open list becomes a closed one. Skills compare both spellings of
 * a GOAT skill as one. That is the change that stops the bot's running work. */
export function narrows(saved: BotTools, next: BotTools): boolean {
  return KINDS.some((k) => {
    const before = saved[k], after = next[k];
    if (allowsAll(after)) return false;
    if (before === "all" || allowsAll(before)) return true;
    if (isExcept(before) && !isExcept(after)) return true;
    if (k === "skills") return skillsNarrow(before, after);
    if (!isExcept(before)) return before.some((n: string) => !allows(after, n));
    return isExcept(after) && after.except.some((n) => !before.except.includes(n));
  });
}

export type ToolsProblem = "too_many" | "too_long";
export function toolsProblem(t: BotTools): ToolsProblem | null {
  for (const k of KINDS) {
    const list = namesOf(t[k]);
    if (list.length > TOOL_NAMES_MAX) return "too_many";
    if (list.some((n) => Array.from(n).length > TOOL_NAME_CHARS_MAX)) return "too_long";
  }
  return null;
}

const ACCESS_LEVELS: readonly ConnectorAccessLevel[] = ["off", "read_only", "read_write"];

function accessRank(level: ConnectorAccessLevel): number {
  return level === "off" ? 0 : level === "read_only" ? 1 : 2;
}

function sameConnectorBindings(
  a: BotConnectorBindings | undefined,
  b: BotConnectorBindings | undefined,
): boolean {
  return JSON.stringify(a ?? null) === JSON.stringify(b ?? null);
}

function connectorsNarrowed(
  saved: BotConnectorBindings | undefined,
  next: BotConnectorBindings | undefined,
): boolean {
  if (!next) return false;
  if (!saved) {
    return (
      next.defaultAccess !== "read_write" ||
      Object.values(next.connectors).some(
        (g) => g !== undefined && (g.access !== "read_write" || g.allowedAccounts !== undefined),
      )
    );
  }
  if (accessRank(next.defaultAccess) < accessRank(saved.defaultAccess)) return true;
  const ids = new Set([...Object.keys(saved.connectors), ...Object.keys(next.connectors)]);
  for (const id of ids) {
    const prev = saved.connectors[id];
    const curr = next.connectors[id];
    const prevAccess = prev?.access ?? saved.defaultAccess;
    const currAccess = curr?.access ?? next.defaultAccess;
    if (accessRank(currAccess) < accessRank(prevAccess)) return true;
    if (curr?.allowedAccounts !== undefined) {
      if (prev?.allowedAccounts === undefined) return true;
      if (prev.allowedAccounts.some((a) => !curr.allowedAccounts?.includes(a))) return true;
    }
  }
  return false;
}

export function ToolsCard({ bot, editable }: { bot: BotProfile; editable: boolean }): ReactNode {
  const tr = useWebT();
  const ids = useId();
  const client = useClient();
  const supported = useBotToolsSupported(client);
  const denylist = useHostCapability(client, "botSkillsDenylist") === true;
  const cmd = useCardCommand(bot.botId + ":tools");
  const connectorsSnap = useConnectorsSnapshot(null, supported === true);
  const botConnectorScopesSupported = connectorsSnap.data?.botConnectorScopesSupported === true;
  const installedConnectors = botConnectorScopesSupported ? (connectorsSnap.data?.connectors ?? []) : [];
  const saved = bot.tools ?? ALL_TOOLS;
  const savedConnectors = bot.connectors;
  const [draft, setDraft] = useState<Draft>({});
  const [connectorsDraft, setConnectorsDraft] = useState<BotConnectorBindings | null>(null);
  const live: Draft = { mcpServers: liveKind(draft.mcpServers, saved.mcpServers), skills: liveKind(draft.skills, saved.skills) };
  const shown: Readonly<Record<Kind, KindDraft>> = {
    mcpServers: live.mcpServers ?? kindDraftOf(saved.mcpServers),
    skills: live.skills ?? kindDraftOf(saved.skills),
  };
  const next: BotTools = { mcpServers: listOf(shown.mcpServers), skills: listOf(shown.skills) };
  const activeConnectors: BotConnectorBindings = connectorsDraft ?? savedConnectors ?? {
    defaultAccess: "read_write",
    policyVersion: 0,
    connectors: {},
  };
  const toolsDirty = KINDS.some((k) => live[k] !== undefined) && !sameTools(next, saved);
  const connectorsDirty =
    connectorsDraft !== null && !sameConnectorBindings(connectorsDraft, savedConnectors);
  const edited = KINDS.some((k) => live[k] !== undefined) || connectorsDraft !== null;
  const dirty = toolsDirty || connectorsDirty;
  const problem = toolsProblem(next);
  const stops =
    (toolsDirty && narrows(saved, next)) ||
    (connectorsDirty && connectorsNarrowed(savedConnectors, connectorsDraft ?? undefined));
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
  const updateConnectorGrant = (
    connectorId: string,
    patch: { readonly access?: ConnectorAccessLevel; readonly allowedAccounts?: string[] | null },
  ) => {
    const existing = activeConnectors.connectors[connectorId];
    const resolvedAccounts =
      patch.allowedAccounts === undefined ? existing?.allowedAccounts : (patch.allowedAccounts ?? undefined);
    const nextGrant: BotConnectorGrant = {
      access: patch.access ?? existing?.access ?? activeConnectors.defaultAccess,
      ...(resolvedAccounts !== undefined ? { allowedAccounts: resolvedAccounts } : {}),
      ...(existing?.allowedTools !== undefined ? { allowedTools: existing.allowedTools } : {}),
      ...(existing?.approvalOverride !== undefined
        ? { approvalOverride: existing.approvalOverride }
        : {}),
    };
    setConnectorsDraft({
      ...activeConnectors,
      connectors: { ...activeConnectors.connectors, [connectorId]: nextGrant },
    });
    cmd.setError(null);
  };
  const toggleAllowedAccount = (
    connectorId: string,
    allAccountIds: readonly string[],
    accountId: string,
  ) => {
    const existing = activeConnectors.connectors[connectorId];
    // Semantics: undefined = all accounts allowed; string[] (including []) = explicit allowlist.
    const current = existing?.allowedAccounts ?? [...allAccountIds];
    const nextList = current.includes(accountId)
      ? current.filter((a) => a !== accountId)
      : [...current, accountId];
    updateConnectorGrant(connectorId, {
      allowedAccounts: nextList,
    });
  };
  const save = async () => {
    if (!dirty || problem || !editable || cmd.busy) return;
    const r = await cmd.run({
      type: "update_bot",
      botId: bot.botId,
      ...(toolsDirty ? { tools: next } : {}),
      ...(connectorsDirty && connectorsDraft ? { connectors: connectorsDraft } : {}),
    });
    if (r?.ok) {
      setDraft({});
      setConnectorsDraft(null);
    }
  };
  const label = (kind: Kind) => kind === "mcpServers"
    ? { all: tr("settings.bot.tools.allowAllMcpServers"), list: tr("settings.bot.tools.allowedMcpServers") }
    : {
      all: tr("settings.bot.tools.allowAllSkills"),
      list: shown.skills.except ? tr("settings.bot.tools.exceptSkills") : tr("settings.bot.tools.allowedSkills"),
    };
  // B-14: skills may also be every one but some; offered when the host keeps that shape (or it is already saved).
  const skillModes = (kind: Kind) => kind === "skills" && (denylist || shown.skills.except);

  const accessLabel = (level: ConnectorAccessLevel) =>
    level === "off"
      ? tr("settings.connectors.access.off")
      : level === "read_only"
        ? tr("settings.connectors.access.read")
        : tr("settings.connectors.access.readWrite");

  return (
    <BotCard title={title} data="tools" busy={cmd.busy} description={tr("settings.bot.tools.description")}
      footer={<>
        {problem ? <InlineError>{problem === "too_many"
          ? tr("settings.bot.tools.tooMany", { max: TOOL_NAMES_MAX })
          : tr("settings.bot.tools.tooLong", { max: TOOL_NAME_CHARS_MAX })}</InlineError>
          : cmd.error ? <InlineError>{cmd.error}</InlineError> : null}
        <Button onClick={() => { setDraft({}); setConnectorsDraft(null); cmd.setError(null); }} disabled={!edited || cmd.busy}>{tr("settings.bot.discard")}</Button>
        <Button primary onClick={() => void save()} disabled={!dirty || Boolean(problem) || !editable || cmd.busy}>{cmd.busy ? tr("settings.bot.saving") : tr("settings.bot.save")}</Button>
      </>}>
      {!dirty && limited(saved) ? <div data-tools-limited="" style={text(13, INK, 500)}>{tr("settings.bot.tools.limitedNote", { name: bot.name })}</div> : null}
      {installedConnectors.length > 0 ? (
        <div data-bot-connector-scopes="" style={{ display: "flex", flexDirection: "column", gap: 8, paddingBottom: 6 }}>
          <div style={text(12, MUTED, 600)}>{tr("settings.connectors.botScopesTitle")}</div>
          <div
            style={{
              borderRadius: 10,
              border: "1px solid var(--border-subtle, var(--goat2-border, #ECECEC))",
              backgroundColor: "var(--surface-code-well, var(--goat2-surface-subtle, #F5F6F8))",
              overflow: "hidden",
            }}
          >
            {installedConnectors.map((conn, connIndex) => {
              const grant = activeConnectors.connectors[conn.id];
              const level = grant?.access ?? activeConnectors.defaultAccess;
              const onRadioKeyDown = (event: KeyboardEvent<HTMLButtonElement>, currentIndex: number) => {
                if (!editable || cmd.busy) return;
                let nextIndex: number | null = null;
                if (event.key === "ArrowRight" || event.key === "ArrowDown") {
                  nextIndex = (currentIndex + 1) % ACCESS_LEVELS.length;
                } else if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
                  nextIndex = (currentIndex - 1 + ACCESS_LEVELS.length) % ACCESS_LEVELS.length;
                } else if (event.key === "Home") {
                  nextIndex = 0;
                } else if (event.key === "End") {
                  nextIndex = ACCESS_LEVELS.length - 1;
                }
                if (nextIndex === null) return;
                const nextOpt = ACCESS_LEVELS[nextIndex];
                if (!nextOpt) return;
                event.preventDefault();
                updateConnectorGrant(conn.id, { access: nextOpt });
                const group = event.currentTarget.parentElement;
                group?.querySelector<HTMLButtonElement>(`[data-bot-connector-access="${conn.id}:${nextOpt}"]`)?.focus();
              };
              return (
                <div
                  key={conn.id}
                  data-bot-connector-row={conn.id}
                  style={{
                    display: "flex",
                    flexDirection: "column",
                    gap: 8,
                    padding: "10px 12px",
                    borderTop: connIndex === 0 ? undefined : `1px solid ${LINE}`,
                  }}
                >
                  <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                    <span style={{ display: "inline-flex", alignItems: "center", gap: 8, minWidth: 0, flex: "1 1 140px" }}>
                      <ConnectorBrandChip connectorId={conn.id} presetId={conn.catalogPresetId} size="sm" />
                      <span
                        style={{
                          ...text(13, INK, 600),
                          minWidth: 0,
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                      >
                        {conn.displayName}
                      </span>
                    </span>
                    <div
                      role="radiogroup"
                      aria-label={conn.displayName}
                      style={{
                        display: "inline-flex",
                        flexShrink: 0,
                        gap: 2,
                        padding: 2,
                        borderRadius: 8,
                        backgroundColor: "var(--surface-bevel-outer, var(--goat2-seg-track, #EFF1F5))",
                      }}
                    >
                      {ACCESS_LEVELS.map((opt, optIdx) => {
                        const active = level === opt;
                        return (
                          <button
                            key={opt}
                            type="button"
                            role="radio"
                            aria-checked={active}
                            tabIndex={active ? 0 : -1}
                            disabled={!editable || cmd.busy}
                            data-bot-connector-access={`${conn.id}:${opt}`}
                            onKeyDown={(ev) => onRadioKeyDown(ev, optIdx)}
                            onClick={() => updateConnectorGrant(conn.id, { access: opt })}
                            style={{
                              height: 24,
                              maxWidth: 112,
                              padding: "0 9px",
                              borderRadius: 6,
                              fontSize: 12,
                              fontWeight: active ? 600 : 500,
                              border: "none",
                              backgroundColor: active
                                ? "var(--fg-primary, var(--goat2-ink, #15171B))"
                                : "transparent",
                              color: active
                                ? "var(--fg-on-primary, var(--goat2-primary-ink, #FFFFFF))"
                                : "var(--fg-muted, var(--goat2-muted, #363E49))",
                              cursor: !editable || cmd.busy ? "default" : "pointer",
                              whiteSpace: "nowrap",
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              flexShrink: 0,
                            }}
                          >
                            {accessLabel(opt)}
                          </button>
                        );
                      })}
                    </div>
                  </div>
                  {level !== "off" && conn.accounts.length > 0 ? (
                    <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 6 }}>
                      <span style={{ ...text(12, MUTED), whiteSpace: "nowrap" }}>
                        {tr("settings.connectors.allowedAccountsLabel")}
                      </span>
                      <button
                        type="button"
                        disabled={!editable || cmd.busy}
                        data-bot-connector-account-all={conn.id}
                        aria-pressed={grant?.allowedAccounts === undefined}
                        onClick={() => updateConnectorGrant(conn.id, { allowedAccounts: null })}
                        style={{
                          display: "inline-flex",
                          alignItems: "center",
                          gap: 4,
                          height: 24,
                          maxWidth: 136,
                          padding: "0 9px",
                          borderRadius: 999,
                          fontSize: 12,
                          fontWeight: grant?.allowedAccounts === undefined ? 600 : 500,
                          border:
                            grant?.allowedAccounts === undefined
                              ? "1px solid transparent"
                              : "1px solid var(--border-subtle, var(--goat2-border, #DADADA))",
                          backgroundColor:
                            grant?.allowedAccounts === undefined
                              ? "var(--fg-primary, var(--goat2-ink, #15171B))"
                              : "var(--surface-well, var(--goat2-surface, #FFFFFF))",
                          color:
                            grant?.allowedAccounts === undefined
                              ? "var(--fg-on-primary, var(--goat2-primary-ink, #FFFFFF))"
                              : "var(--fg-muted, var(--goat2-muted, #363E49))",
                          cursor: !editable || cmd.busy ? "default" : "pointer",
                          whiteSpace: "nowrap",
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          flexShrink: 0,
                        }}
                      >
                        {tr("settings.connectors.allAccounts")}
                      </button>
                      {conn.accounts.map((acct) => {
                        const selected =
                          grant?.allowedAccounts === undefined ||
                          grant.allowedAccounts.includes(acct.id);
                        return (
                          <button
                            key={acct.id}
                            type="button"
                            disabled={!editable || cmd.busy}
                            data-bot-connector-account={`${conn.id}:${acct.id}`}
                            aria-pressed={selected}
                            onClick={() =>
                              toggleAllowedAccount(
                                conn.id,
                                conn.accounts.map((a) => a.id),
                                acct.id,
                              )
                            }
                            style={{
                              display: "inline-flex",
                              alignItems: "center",
                              gap: 4,
                              height: 24,
                              maxWidth: 168,
                              padding: "0 9px",
                              borderRadius: 999,
                              fontSize: 12,
                              fontWeight: selected ? 600 : 500,
                              border: selected
                                ? "1px solid transparent"
                                : "1px solid var(--border-subtle, var(--goat2-border, #DADADA))",
                              backgroundColor: selected
                                ? "var(--surface-row-selected, var(--goat2-surface-muted, #E0E4EB))"
                                : "var(--surface-well, var(--goat2-surface, #FFFFFF))",
                              color: selected
                                ? "var(--fg-primary, var(--goat2-ink, #15171B))"
                                : "var(--fg-muted, var(--goat2-muted, #363E49))",
                              cursor: !editable || cmd.busy ? "default" : "pointer",
                              whiteSpace: "nowrap",
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              flexShrink: 0,
                            }}
                          >
                            {selected ? (
                              <svg width="11" height="11" viewBox="0 0 16 16" fill="none" aria-hidden="true" style={{ flexShrink: 0 }}>
                                <path d="M3.5 8.5 6.5 11.5 12.5 4.5" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
                              </svg>
                            ) : null}
                            <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>{acct.label}</span>
                          </button>
                        );
                      })}
                      {grant?.allowedAccounts?.length === 0 ? (
                        <span data-bot-connector-no-accounts={conn.id} style={text(12, MUTED)}>
                          {tr("settings.connectors.noAccountsAllowed")}
                        </span>
                      ) : null}
                    </div>
                  ) : null}
                </div>
              );
            })}
          </div>
        </div>
      ) : null}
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
                {skillModes(kind) ? (
                  <div role="radiogroup" aria-label={tr("settings.bot.tools.skillsMode")} data-tools-skill-mode=""
                    style={{ display: "flex", gap: 6, paddingBottom: 4 }}>
                    {([false, true] as const).map((except) => {
                      const selected = shown.skills.except === except;
                      return (
                        <button key={String(except)} type="button" role="radio" aria-checked={selected}
                          disabled={!editable || cmd.busy} onClick={() => edit("skills", { except })}
                          style={{
                            height: 24,
                            padding: "0 10px",
                            borderRadius: 999,
                            fontSize: 12,
                            fontWeight: selected ? 600 : 500,
                            border: selected
                              ? "1px solid transparent"
                              : "1px solid var(--border-subtle, var(--goat2-border, #DADADA))",
                            backgroundColor: selected
                              ? "var(--surface-row-selected, var(--goat2-surface-muted, #E0E4EB))"
                              : "var(--surface-well, var(--goat2-surface, #FFFFFF))",
                            color: selected
                              ? "var(--fg-primary, var(--goat2-ink, #15171B))"
                              : "var(--fg-muted, var(--goat2-muted, #363E49))",
                            cursor: !editable || cmd.busy ? "default" : "pointer",
                          }}>
                          {except ? tr("settings.bot.tools.skillsAllBut") : tr("settings.bot.tools.skillsOnly")}
                        </button>
                      );
                    })}
                  </div>
                ) : null}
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

