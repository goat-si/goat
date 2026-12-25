// App Connections: one dialog to find an app, connect it, sign in again and disconnect it, opened from Bot Home. The list
// and each app's page share the dialog, so finishing a sign-in in the browser comes back to the same place, updated.
// Every control calls the host (appConnectionsStore.ts); an app the host cannot connect offers no connect button.
import type { ConnectorTopic } from "@goat2/contracts-rs";
import { useId, useRef, useState, type ReactNode } from "react";
import { Button } from "../components/ui/button.tsx";
import { Dialog, DialogPopup, DialogTitle } from "../components/ui/dialog.tsx";
import { useGlobalSkillsFeed } from "../globalSkillsFeed.ts";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import "../i18n/groups/appConnections.ts";
import { ConnectorBrandChip } from "../settings/connectors/ConnectorBrandChip.tsx";
import { refreshConnectors } from "../settings/connectors/connectorsStore.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { AppConnectionPage } from "./AppConnectionPage.tsx";
import type { AiTransfer } from "./aiTransfer.ts";
import { useGoogleAi } from "./GoogleConsent.tsx";
import { appDescription, setupCue, STATE_LINE } from "./appConnectionsCopy.ts";
import {
  appEntries,
  appSections,
  availableTopics,
  connectedCount,
  filterApps,
  type AppEntry,
  type AppSectionId,
} from "./appConnectionsModel.ts";
import { cancelConnect, closeAppConnections, connectApp, showApp, turnOnApp, useAppConnectionsData, useAppConnectionsState } from "./appConnectionsStore.ts";
import { BackIcon, ChevronIcon, CloseIcon, SearchIcon, SkillIcon } from "./icons.tsx";
import "./appConnections.css";

export interface AppConnectionsDialogProps {
  /** Opens a channel's own setup (Slack, Discord, Telegram) in Settings. */
  readonly onOpenChannel: (platform: string) => void;
  /** Opens Settings > Skills & MCP, where approvals and fine-grained rules live. */
  readonly onOpenAdvanced: () => void;
  /** Opens the main bot's settings, where its AI is chosen. */
  readonly onSwitchAi: () => void;
}

const TOPIC_LABEL: Readonly<Record<ConnectorTopic, WebTranslationKey>> = {
  productivity: "appConnections.topic.productivity",
  communication: "appConnections.topic.communication",
  developer: "appConnections.topic.developer",
  design: "appConnections.topic.design",
  device: "appConnections.topic.device",
};

const SECTION_LABEL: Readonly<Record<AppSectionId, WebTranslationKey>> = {
  yours: "appConnections.section.yours",
  recommended: "appConnections.section.recommended",
  featured: "appConnections.section.featured",
  more: "appConnections.section.more",
};

/** Most skills listed for one search; the settings page holds the full list. */
const SKILLS_MAX = 6;

export function AppConnectionsDialog({ onOpenChannel, onOpenAdvanced, onSwitchAi }: AppConnectionsDialogProps) {
  const { open } = useAppConnectionsState();
  return (
    <Dialog open={open} onOpenChange={(next) => { if (!next) closeAppConnections(); }}>
      <DialogPopup className="ac-popup" data-app-connections="" showCloseButton={false}>
        <AppConnectionsContent
          onOpenChannel={(platform) => { closeAppConnections(); onOpenChannel(platform); }}
          onOpenAdvanced={() => { closeAppConnections(); onOpenAdvanced(); }}
          onSwitchAi={() => { closeAppConnections(); onSwitchAi(); }}
        />
      </DialogPopup>
    </Dialog>
  );
}

function AppConnectionsContent({ onOpenChannel, onOpenAdvanced, onSwitchAi }: AppConnectionsDialogProps) {
  const t = useWebT();
  const live = useHostSelector((s) => s.connection === "open", Object.is);
  const { appId, flows } = useAppConnectionsState();
  const { connectors, oauth } = useAppConnectionsData(true);
  const [text, setText] = useState("");
  const [topic, setTopic] = useState<ConnectorTopic | null>(null);
  const [connectedOnly, setConnectedOnly] = useState(false);
  const entries = appEntries(connectors.data, oauth.connections, flows);
  const current = appId === null ? null : entries.find((entry) => entry.id === appId || entry.presetId === appId) ?? null;
  const count = connectedCount(entries);
  // One sign-in is prepared at a time; the others wait for that short moment instead of failing.
  const busy = oauth.busy !== null || Object.values(flows).some((flow) => flow.kind === "starting");
  const close = (
    <button type="button" className="ac-icon-button" aria-label={t("appConnections.close")} data-app-connections-close="" onClick={closeAppConnections}>
      <CloseIcon />
    </button>
  );

  if (current !== null) {
    return (
      <>
        <header className="ac-header">
          <button type="button" className="ac-back" autoFocus data-app-back="" onClick={() => showApp(null)}>
            <BackIcon />
            <span>{t("appConnections.back")}</span>
          </button>
          {close}
        </header>
        <DialogTitle className="ac-visually-hidden">{current.name}</DialogTitle>
        <AppConnectionPage key={current.id} entry={current} entries={entries} oauth={oauth} live={live} busy={busy}
          tools={connectors.data?.connectorTools?.[current.id] ?? null} reviewTools={connectors.data?.reviewToolDetails?.[current.id] ?? null}
          onOpenChannel={onOpenChannel} onOpenAdvanced={onOpenAdvanced} onSwitchAi={onSwitchAi} />
      </>
    );
  }

  const topics = availableTopics(entries);
  // A topic that stopped being offered (its last app went away) falls back to every app.
  const shownTopic = topic !== null && topics.includes(topic) ? topic : null;
  const filtered = filterApps(entries, { text, topic: shownTopic, connectedOnly }, (entry) => appDescription(entry, t));
  const searching = text.trim() !== "";
  const flat = searching || shownTopic !== null || connectedOnly;
  const loading = connectors.data === null && (connectors.status === "idle" || connectors.status === "loading");

  return (
    <>
      <header className="ac-header">
        <DialogTitle className="ac-title">{t("appConnections.title")}</DialogTitle>
        {connectors.data !== null ? (
          <button type="button" className="ac-count" data-app-connected-count={count} aria-pressed={connectedOnly} aria-label={t("appConnections.showConnected", { count })}
            onClick={() => { setConnectedOnly((on) => !on); setTopic(null); }}>
            {t("appConnections.connectedCount", { count })}
          </button>
        ) : null}
        {close}
      </header>
      {topics.length > 1 ? (
        <div className="ac-topics" role="group" aria-label={t("appConnections.topicsLabel")}>
          {([null, ...topics] as const).map((id) => (
            <button key={id ?? "all"} type="button" className="ac-topic" data-app-topic={id ?? "all"} aria-pressed={shownTopic === id && !connectedOnly}
              onClick={() => { setTopic(id); setConnectedOnly(false); }}>
              {t(id === null ? "appConnections.topic.all" : TOPIC_LABEL[id])}
            </button>
          ))}
        </div>
      ) : null}
      <div className="ac-body" data-app-list="">
        {!live && connectors.data !== null ? <p className="ac-notice" role="status" data-app-offline="">{t("appConnections.offlineSaved")}</p> : null}
        {loading && live ? <ListSkeleton label={t("appConnections.loading")} /> : null}
        {connectors.data === null && !live ? (
          <Message kind="offline" title={t("appConnections.offlineTitle")} body={t("appConnections.offlineBody")} />
        ) : connectors.status === "error" && connectors.data === null ? (
          <Message kind="error" title={t("appConnections.errorTitle")} body={t("appConnections.errorBody")}
            action={<Button variant="outline" data-app-retry="" onClick={() => void refreshConnectors(null)}>{t("appConnections.retry")}</Button>} />
        ) : null}
        {connectors.data !== null ? (
          <>
            {flat ? (
              filtered.length > 0 ? (
                <Section title={searching ? t("appConnections.section.results") : null}>
                  {filtered.map((entry) => <AppRow key={entry.id} entry={entry} live={live} busy={busy} onOpenChannel={onOpenChannel} onOpenAdvanced={onOpenAdvanced} />)}
                </Section>
              ) : null
            ) : appSections(filtered).map((section) => (
              <Section key={section.id} id={section.id} title={t(SECTION_LABEL[section.id])}>
                {section.entries.map((entry) => <AppRow key={entry.id} entry={entry} live={live} busy={busy} onOpenChannel={onOpenChannel} onOpenAdvanced={onOpenAdvanced} />)}
              </Section>
            ))}
            {searching ? (
              <SkillResults query={text} noApps={filtered.length === 0} onOpen={onOpenAdvanced} onClear={() => setText("")} />
            ) : filtered.length === 0 && connectedOnly ? (
              <Message kind="empty" title={t("appConnections.emptyConnectedTitle")} body={t("appConnections.emptyConnectedBody")}
                action={<Button variant="outline" data-app-browse="" onClick={() => setConnectedOnly(false)}>{t("appConnections.browse")}</Button>} />
            ) : null}
          </>
        ) : null}
      </div>
      <SearchDock value={text} onChange={setText} />
    </>
  );
}

function SearchDock({ value, onChange }: { readonly value: string; readonly onChange: (value: string) => void }) {
  const t = useWebT();
  const input = useRef<HTMLInputElement>(null);
  return (
    <div className="ac-dock">
      <label className="ac-search">
        <SearchIcon />
        <input ref={input} type="search" value={value} data-app-search="" aria-label={t("appConnections.search")} placeholder={t("appConnections.search")}
          onChange={(event) => onChange(event.target.value)}
          onKeyDown={(event) => {
            if (isImeComposingEvent(event)) { event.stopPropagation(); return; }
            // The first Escape empties the field; the next one closes the dialog.
            if (event.key === "Escape" && value !== "") { event.preventDefault(); event.stopPropagation(); onChange(""); }
          }} />
        {value !== "" ? (
          <button type="button" className="ac-icon-button" data-app-search-clear="" aria-label={t("appConnections.clearSearch")} onClick={() => { onChange(""); input.current?.focus(); }}>
            <CloseIcon size={14} />
          </button>
        ) : null}
      </label>
    </div>
  );
}

function Section({ id, title, children }: { readonly id?: AppSectionId; readonly title: string | null; readonly children: ReactNode }) {
  const titleId = useId();
  return (
    <section className="ac-section" data-app-section={id} {...(title === null ? {} : { "aria-labelledby": titleId })}>
      {title !== null ? <h3 id={titleId} className="ac-section-title">{title}</h3> : null}
      <ul className="ac-list">{children}</ul>
    </section>
  );
}

type RowProps = Pick<AppConnectionsDialogProps, "onOpenChannel" | "onOpenAdvanced">;

function AppRow({ entry, live, busy, onOpenChannel, onOpenAdvanced }: { readonly entry: AppEntry; readonly live: boolean; readonly busy: boolean } & RowProps) {
  const t = useWebT();
  const { ai, askAgain, askFirst } = useGoogleAi(entry.id);
  const { leftId } = useAppConnectionsState();
  const confirm = entry.isGoogle && entry.state === "connected" && askAgain;
  const line = confirm ? (ai.blocked === null ? "appConnections.google.changedShort" : "appConnections.google.blockedShort") : STATE_LINE[entry.state];
  return (
    <li className="ac-row" data-app-row={entry.presetId} data-app-state={entry.state} {...(confirm ? { "data-app-confirm": "" } : {})}>
      <button type="button" className="ac-row-main" autoFocus={leftId === entry.id} onClick={() => showApp(entry.id)}>
        <ConnectorBrandChip connectorId={entry.id} presetId={entry.presetId} size="lg" />
        <span className="ac-row-text">
          <span className="ac-row-name">{entry.name}</span>
          <span className="ac-row-line" {...(line ? { "data-state-line": "" } : {})}>
            {line ? t(line) : appDescription(entry, t)}
            {line === undefined && setupCue(entry) !== null ? <span className="ac-row-cue" data-app-setup-cue=""> · {t(setupCue(entry) ?? "appConnections.cue.setup")}</span> : null}
          </span>
        </span>
      </button>
      {confirm ? (
        <Button className="ac-action" data-app-action={entry.presetId} aria-label={t("appConnections.actionFor", { action: t("appConnections.google.check"), name: entry.name })} onClick={() => showApp(entry.id)}>
          {t("appConnections.google.check")}
        </Button>
      ) : <RowAction entry={entry} live={live} busy={busy} ai={ai} askFirst={askFirst} onOpenChannel={onOpenChannel} onOpenAdvanced={onOpenAdvanced} />}
    </li>
  );
}

/** The one thing to do next. Its accessible name always says which app. */
function RowAction({ entry, live, busy, ai, askFirst, onOpenChannel, onOpenAdvanced }: { readonly entry: AppEntry; readonly live: boolean; readonly busy: boolean; readonly ai: AiTransfer; readonly askFirst: boolean } & RowProps) {
  const t = useWebT();
  const button = (key: WebTranslationKey, onClick: () => void, options: { readonly strong?: boolean; readonly quiet?: boolean; readonly waits?: boolean } = {}) => (
    <Button className="ac-action" variant={options.strong ? "default" : options.quiet ? "ghost-muted" : "outline"} disabled={!live || (options.waits === true && busy)}
      data-app-action={entry.presetId} aria-label={t("appConnections.actionFor", { action: t(key), name: entry.name })} onClick={onClick}>
      {t(key)}
    </Button>
  );
  const open = () => showApp(entry.id);
  switch (entry.state) {
    case "unavailable":
      return null;
    case "connected":
      return (
        <button type="button" className="ac-manage" data-app-action={entry.presetId} aria-label={t("appConnections.manage", { name: entry.name })}
          onClick={entry.kind === "channel" ? () => onOpenChannel(entry.presetId) : open}>
          <span>{t("appConnections.state.connected")}</span>
          <ChevronIcon />
        </button>
      );
    case "connecting":
      return button("appConnections.action.cancel", () => cancelConnect(entry.id), { quiet: true });
    case "review":
      return button("appConnections.action.review", open, { strong: true });
    case "needs_login":
      return button("appConnections.action.signInAgain", entry.isGoogle && askFirst ? open : () => void connectApp(entry, { ai }), { strong: true, waits: true });
    case "off":
      return button("appConnections.action.turnOn", entry.isGoogle && askFirst ? open : () => void turnOnApp(entry));
    case "approval":
    case "added":
      return button("appConnections.action.open", onOpenAdvanced);
    case "not_connected":
    case "cancelled":
    case "failed": {
      if (entry.kind === "channel") return button("appConnections.action.setUp", () => onOpenChannel(entry.presetId));
      if (entry.needsClient) return button("appConnections.action.setUp", open);
      // The person agrees to what happens with Google content on the app's page before Google's own page opens.
      if (entry.isGoogle) return button("appConnections.action.connect", open);
      return button(entry.state === "failed" ? "appConnections.action.tryAgain" : "appConnections.action.connect", () => void connectApp(entry), { waits: true });
    }
  }
}

function SkillResults({ query, noApps, onOpen, onClear }: { readonly query: string; readonly noApps: boolean; readonly onOpen: () => void; readonly onClear: () => void }) {
  const t = useWebT();
  const client = useClient();
  const feed = useGlobalSkillsFeed(client);
  const needle = query.trim().toLowerCase();
  const skills = feed.skills.filter((skill) => skill.name.toLowerCase().includes(needle) || (skill.description ?? "").toLowerCase().includes(needle));
  if (skills.length === 0) {
    return noApps ? (
      <Message kind="empty" title={t("appConnections.noMatchTitle", { query: query.trim() })} body={t("appConnections.noMatchBody")}
        action={<Button variant="outline" data-app-search-reset="" onClick={onClear}>{t("appConnections.clearSearch")}</Button>} />
    ) : null;
  }
  return (
    <Section title={t("appConnections.section.skills")}>
      {skills.slice(0, SKILLS_MAX).map((skill) => (
        <li key={skill.name} className="ac-row" data-app-skill={skill.name}>
          <button type="button" className="ac-row-main" onClick={onOpen}>
            <span className="ac-skill-icon"><SkillIcon /></span>
            <span className="ac-row-text">
              <span className="ac-row-name">{skill.name}</span>
              <span className="ac-row-line">{skill.description ?? t("appConnections.skill")}</span>
            </span>
            <ChevronIcon />
          </button>
        </li>
      ))}
    </Section>
  );
}

function ListSkeleton({ label }: { readonly label: string }) {
  return (
    <div role="status" aria-busy="true" data-app-loading="">
      <span className="ac-visually-hidden">{label}</span>
      <div className="ac-skeleton" data-goat-skeleton-delay="" aria-hidden="true">
        {["58%", "44%", "66%", "50%", "60%"].map((width) => (
          <div key={width} className="ac-skeleton-row">
            <span className="goat2-skeleton-bar ac-skeleton-icon" />
            <span className="ac-skeleton-text">
              <span className="goat2-skeleton-bar" style={{ width: "32%" }} />
              <span className="goat2-skeleton-bar" style={{ width }} />
            </span>
          </div>
        ))}
      </div>
    </div>
  );
}

function Message({ kind, title, body, action }: { readonly kind: "empty" | "error" | "offline"; readonly title: string; readonly body: string; readonly action?: ReactNode }) {
  return (
    <div className="ac-message" role={kind === "error" ? "alert" : "status"} data-app-message={kind}>
      <p className="ac-message-title">{title}</p>
      <p className="ac-message-body">{body}</p>
      {action}
    </div>
  );
}
