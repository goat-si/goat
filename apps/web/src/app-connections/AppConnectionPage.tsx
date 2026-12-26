// One app's page in App Connections: what it can do, what the person does next, and once connected the account, a new
// sign-in and disconnect. Google apps start here on purpose: until GOAT has its own approved Google client the person
// makes one (the host says so with requiresAppRegistration and ownClientIds). When the host ships an approved client those
// two facts change and the same page shows the plain sign-in button.
import type { ConnectorToolSummary, ExternalActionClass } from "@goat2/contracts-rs";
import { useId, useState, type FormEvent, type ReactNode } from "react";
import { Button } from "../components/ui/button.tsx";
import { Input } from "../components/ui/input.tsx";
import { useWebLocale, useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { ConnectorBrandChip } from "../settings/connectors/ConnectorBrandChip.tsx";
import type { McpOAuthSnapshot } from "../settings/mcp/mcpOAuthClient.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import { appDescription, problemText } from "./appConnectionsCopy.ts";
import { isGoogleClientId, usesSignIn, type AppEntry } from "./appConnectionsModel.ts";
import { GoogleConsent, useGoogleAi } from "./GoogleConsent.tsx";
import { openLink } from "./openLink.ts";
import { allowApp, cancelConnect, connectApp, confirmAi, disconnectApp, showApp, turnOffApp, turnOnApp } from "./appConnectionsStore.ts";

/** Google's one-page setup for a client that works only for the person's own account, with a desktop app preselected. */
export const GOOGLE_SETUP_URL = "https://console.cloud.google.com/auth/overview/personal?apis=ws,wsmcp,tasksmcp&clientType=desktop&isAgent=true";

interface PageProps {
  readonly entry: AppEntry;
  readonly entries: readonly AppEntry[];
  readonly oauth: McpOAuthSnapshot;
  readonly live: boolean;
  readonly busy: boolean;
  readonly tools: readonly ConnectorToolSummary[] | null;
  readonly reviewTools: readonly ConnectorToolSummary[] | null;
  readonly onOpenChannel: (platform: string) => void;
  readonly onOpenAdvanced: () => void;
  readonly onSwitchAi: () => void;
}

export function AppConnectionPage(props: PageProps) {
  const { entry } = props;
  const t = useWebT();
  return (
    <div className="ac-body ac-page" data-app-page={entry.presetId} data-app-state={entry.state}>
      <div className="ac-page-head">
        <ConnectorBrandChip connectorId={entry.id} presetId={entry.presetId} size="xl" />
        <h2 className="ac-page-name">{entry.name}</h2>
        <p className="ac-page-line">{appDescription(entry, t)}</p>
      </div>
      {entry.problem !== null && entry.state !== "cancelled" ? (
        <p className="ac-problem" role="alert" data-app-problem={entry.problem}>{problemText(entry, t)}</p>
      ) : null}
      <PageBody {...props} />
    </div>
  );
}

function PageBody(props: PageProps) {
  const { entry, live, busy, onOpenChannel, onOpenAdvanced } = props;
  const t = useWebT();
  switch (entry.state) {
    case "unavailable":
      return <Block body={t(entry.unavailable === "not_released" ? "appConnections.unavailable.notReleased" : entry.unavailable === "needs_provider_approval" ? "appConnections.unavailable.approval" : "appConnections.state.unavailable", { name: entry.name })} />;
    case "connecting":
      return <Connecting {...props} />;
    case "review":
      return <Review {...props} />;
    case "connected":
      if (entry.kind === "channel") {
        return (
          <Block body={t("appConnections.channel.connected")}>
            <Button variant="outline" disabled={!live} data-app-primary="" onClick={() => onOpenChannel(entry.presetId)}>{t("appConnections.action.openSettings")}</Button>
          </Block>
        );
      }
      return <Connected {...props} />;
    case "needs_login":
      return (
        <>
          <Block title={t("appConnections.needsLogin.title")} body={t("appConnections.needsLogin.body", { name: entry.name })} />
          <SignInAgain {...props} asksAtOnce />
          <Disconnect entry={entry} live={live} busy={busy} />
        </>
      );
    case "off":
      if (entry.isGoogle) return <GoogleTurnOn {...props} />;
      return (
        <Block body={t("appConnections.off.body")}>
          <Button variant="outline" disabled={!live} data-app-primary="" onClick={() => void turnOnApp(entry)}>{t("appConnections.action.turnOn")}</Button>
        </Block>
      );
    case "approval":
    case "added":
      return (
        <Block body={t(entry.state === "approval" ? "appConnections.approval.body" : "appConnections.added.body")}>
          <Button variant="outline" data-app-primary="" onClick={onOpenAdvanced}>{t("appConnections.action.openSettings")}</Button>
        </Block>
      );
    case "not_connected":
    case "failed":
    case "cancelled":
      if (entry.kind === "channel") {
        return (
          <Block body={t("appConnections.channel.body")}>
            <Button disabled={!live} data-app-primary="" onClick={() => onOpenChannel(entry.presetId)}>{t("appConnections.action.openSettings")}</Button>
          </Block>
        );
      }
      if (entry.isGoogle) return entry.needsClient ? <GoogleSetup {...props} onBack={null} /> : <GoogleConnect {...props} />;
      // Another service's client (Microsoft 365) is saved in Settings. The setup page here is Google's.
      if (entry.needsClient) {
        return (
          <Block body={t("appConnections.channel.body")}>
            <Button disabled={!live} data-app-primary="" onClick={onOpenAdvanced}>{t("appConnections.action.openSettings")}</Button>
          </Block>
        );
      }
      return (
        <Block title={entry.state === "cancelled" ? t("appConnections.state.cancelled") : null} body={t("appConnections.connect.body", { name: entry.name })} note={t("appConnections.privacy.any")}>
          <Button disabled={!live || busy} data-app-primary="" onClick={() => void connectApp(entry)}>
            {t(entry.state === "failed" ? "appConnections.action.tryAgain" : "appConnections.action.connect")}
          </Button>
        </Block>
      );
  }
}

function Block({ title = null, body, note = null, children }: { readonly title?: string | null; readonly body: string; readonly note?: string | null; readonly children?: ReactNode }) {
  return (
    <section className="ac-block">
      {title !== null ? <h3 className="ac-block-title">{title}</h3> : null}
      <p className="ac-block-body">{body}</p>
      {note !== null ? <p className="ac-block-note" data-app-privacy="">{note}</p> : null}
      {children ? <div className="ac-block-actions">{children}</div> : null}
    </section>
  );
}

function Connecting({ entry, oauth, live, busy }: PageProps) {
  const t = useWebT();
  const { ai, askFirst } = useGoogleAi(entry.id);
  const link = oauth.authorization?.server === entry.id ? oauth.authorization : null;
  return (
    <section className="ac-block" role="status">
      <h3 className="ac-block-title">{t("appConnections.connecting.title")}</h3>
      <p className="ac-block-body">{t(link !== null && !link.opened ? "appConnections.connecting.blocked" : "appConnections.connecting.body", { name: entry.name })}</p>
      <div className="ac-block-actions">
        {/* The page's address lives in the window that asked for it. After a reload, or from another window, a new sign-in
            replaces the waiting one. */}
        <Button variant={link !== null && !link.opened ? "default" : "outline"} disabled={link === null && (!live || busy)} data-app-open-again=""
          onClick={() => { if (link !== null && !(entry.isGoogle && askFirst)) openLink(link.url); else void connectApp(entry, { ai }); }}>
          {t("appConnections.connecting.openAgain")}
        </Button>
        <Button variant="ghost-muted" className="ac-text-action" data-app-cancel="" onClick={() => cancelConnect(entry.id)}>{t("appConnections.action.cancel")}</Button>
      </div>
    </section>
  );
}

const ACCESS: readonly { readonly cls: ExternalActionClass; readonly label: WebTranslationKey; readonly asks: boolean }[] = [
  { cls: "read_only", label: "appConnections.access.read", asks: false },
  { cls: "write", label: "appConnections.access.write", asks: false },
  { cls: "external_send", label: "appConnections.access.send", asks: true },
  { cls: "high_risk_one_shot", label: "appConnections.access.risk", asks: true },
];

/** What the app lets GOAT do, as counts of plain kinds. The names behind them are the app's own technical ones. */
function AccessList({ tools }: { readonly tools: readonly ConnectorToolSummary[] }) {
  const t = useWebT();
  return (
    <dl className="ac-facts" data-app-access="">
      {ACCESS.map(({ cls, label, asks }) => {
        const count = tools.filter((tool) => tool.actionClass === cls).length;
        return count === 0 ? null : (
          <div key={cls} className="ac-fact" data-app-access-kind={cls}>
            <dt>{t(label)}</dt>
            <dd>{asks ? t("appConnections.access.countAsks", { count }) : t("appConnections.access.count", { count })}</dd>
          </div>
        );
      })}
    </dl>
  );
}

function Review(props: PageProps) {
  const { entry, live, reviewTools } = props;
  const t = useWebT();
  const [saving, setSaving] = useState(false);
  return (
    <section className="ac-block">
      <h3 className="ac-block-title">{t("appConnections.review.title", { name: entry.name })}</h3>
      {reviewTools !== null && reviewTools.length > 0 ? (
        <>
          <p className="ac-block-body">{t("appConnections.review.body")}</p>
          <AccessList tools={reviewTools} />
          <div className="ac-block-actions">
            <Button disabled={!live || saving} data-app-primary="" onClick={() => { setSaving(true); void allowApp(entry).finally(() => setSaving(false)); }}>{t("appConnections.review.allow")}</Button>
            <Button variant="ghost-muted" className="ac-text-action" data-app-later="" onClick={() => showApp(null)}>{t("appConnections.review.later")}</Button>
          </div>
        </>
      ) : (
        <>
          {/* The host read the list before it restarted. Nobody allows what they cannot see, so it is read again. */}
          <p className="ac-block-body">{t("appConnections.review.unknown", { name: entry.name })}</p>
          {usesSignIn(entry) ? <SignInAgain {...props} /> : (
            <div className="ac-block-actions">
              <Button disabled={!live} data-app-primary="" onClick={props.onOpenAdvanced}>{t("appConnections.action.openSettings")}</Button>
            </div>
          )}
        </>
      )}
    </section>
  );
}

function Connected(props: PageProps) {
  const { entry, live, busy, tools, onOpenAdvanced, onSwitchAi } = props;
  const t = useWebT();
  const locale = useWebLocale();
  const accounts = entry.record?.accounts ?? [];
  const signedInAt = entry.connection?.updatedAtMs ?? null;
  const signsIn = usesSignIn(entry);
  // The question above is about the same thing: it is answered first.
  const { askAgain } = useGoogleAi(entry.id);
  return (
    <>
      {entry.isGoogle ? <GoogleAskAgain entry={entry} live={live} onSwitchAi={onSwitchAi} /> : null}
      {signsIn ? (
        <section className="ac-block">
          <h3 className="ac-block-title">{t("appConnections.account.title")}</h3>
          <dl className="ac-facts" data-app-accounts="">
            {(accounts.length > 0 ? accounts : [{ id: "default", label: "default", needsSignIn: false }]).map((account) => (
              <div key={account.id} className="ac-fact">
                {/* The host repeats the slot id when the app did not say who signed in. */}
                <dt className="ac-account">{account.label !== account.id ? account.label : t("appConnections.account.unnamed", { name: entry.name })}</dt>
                <dd>{account.needsSignIn ? t("appConnections.account.signedOut") : signedInAt !== null && accounts.length <= 1
                  ? t("appConnections.account.since", { date: new Intl.DateTimeFormat(locale, { dateStyle: "medium" }).format(signedInAt) })
                  : t("appConnections.account.signedIn")}</dd>
              </div>
            ))}
          </dl>
          {entry.isGoogle && askAgain ? null : <SignInAgain {...props} quiet />}
        </section>
      ) : (
        <Block body={t("appConnections.saved.body")}>
          <Button variant="outline" disabled={!live || busy} data-app-turn-off="" onClick={() => void turnOffApp(entry)}>{t("appConnections.action.turnOff")}</Button>
          <Button variant="ghost-muted" className="ac-text-action" data-app-settings="" onClick={onOpenAdvanced}>{t("appConnections.action.openSettings")}</Button>
        </Block>
      )}
      {tools !== null && tools.length > 0 ? (
        <section className="ac-block">
          <h3 className="ac-block-title">{t("appConnections.access.title")}</h3>
          <AccessList tools={tools} />
          <div className="ac-block-actions">
            <Button variant="ghost-muted" className="ac-text-action" data-app-advanced="" onClick={onOpenAdvanced}>{t("appConnections.action.advanced")}</Button>
          </div>
        </section>
      ) : null}
      {signsIn ? <Disconnect entry={entry} live={live} busy={busy} /> : null}
    </>
  );
}

function Disconnect({ entry, live, busy }: Pick<PageProps, "entry" | "live" | "busy">) {
  const t = useWebT();
  const [asking, setAsking] = useState(false);
  const { ai } = useGoogleAi(entry.id);
  if (!asking) {
    return (
      <div className="ac-block">
        <Button variant="ghost-destructive" className="ac-text-action" disabled={!live || busy} data-app-disconnect="" onClick={() => setAsking(true)}>{t("appConnections.disconnect.action")}</Button>
      </div>
    );
  }
  return (
    <section className="ac-block" role="alertdialog" aria-label={t("appConnections.disconnect.title", { name: entry.name })} data-app-disconnect-confirm="">
      <h3 className="ac-block-title">{t("appConnections.disconnect.title", { name: entry.name })}</h3>
      <p className="ac-block-body">{t("appConnections.disconnect.body")}</p>
      {/* A sign-out deletes nothing. The host only notes that the data stayed. */}
      {entry.isGoogle ? <p className="ac-block-body" data-app-data-stays="">{t("appConnections.disconnect.googleData")}</p> : null}
      <div className="ac-block-actions">
        <Button variant="destructive-outline" autoFocus disabled={!live || busy} data-app-disconnect-yes="" onClick={() => void disconnectApp(entry, ai)}>{t("appConnections.disconnect.action")}</Button>
        <Button variant="ghost-muted" className="ac-text-action" data-app-disconnect-no="" onClick={() => setAsking(false)}>{t("appConnections.disconnect.keep")}</Button>
      </div>
    </section>
  );
}

/** A saved client can be a mistyped one: the same form replaces it. */
function ChangeClient({ entry, onChange }: { readonly entry: AppEntry; readonly onChange: () => void }) {
  const t = useWebT();
  const { ai } = useGoogleAi(entry.id);
  // With an AI that may not get the data there is no sign-in the client could be wrong for. Only Google's client is set here.
  if (!entry.isGoogle || !entry.ownClient || ai.blocked !== null) return null;
  return <Button variant="ghost-muted" className="ac-text-action" data-app-change-client="" onClick={onChange}>{t("appConnections.setup.change")}</Button>;
}

/** The host switches a Google app on only with an agreement for the AI that answers now. */
function GoogleTurnOn({ entry, live, busy, onSwitchAi }: PageProps) {
  const t = useWebT();
  const { ai, askFirst } = useGoogleAi(entry.id);
  return (
    <>
      <Block body={t("appConnections.off.body")}>
        {askFirst ? null : <Button variant="outline" disabled={!live} data-app-primary="" onClick={() => void turnOnApp(entry)}>{t("appConnections.action.turnOn")}</Button>}
      </Block>
      {askFirst ? <GoogleConsent entry={entry} ai={ai} onSwitchAi={onSwitchAi} disabled={!live || busy} agreeLabel="appConnections.google.confirm" onAgree={() => void turnOnApp(entry, ai)} onCancel={() => showApp(null)} /> : null}
    </>
  );
}

function GoogleConnect(props: PageProps) {
  const { entry, live, busy, onSwitchAi } = props;
  const t = useWebT();
  const { ai } = useGoogleAi(entry.id);
  const [changing, setChanging] = useState(false);
  if (changing) return <GoogleSetup {...props} onBack={() => setChanging(false)} />;
  return (
    <section className="ac-block">
      {entry.state === "cancelled" ? <p className="ac-block-body">{t("appConnections.state.cancelled")}</p> : null}
      <GoogleConsent entry={entry} ai={ai} onSwitchAi={onSwitchAi} disabled={!live || busy} agreeLabel="appConnections.google.connect" onAgree={() => void connectApp(entry, { agreedTo: ai })} onCancel={() => showApp(null)} />
      <div className="ac-block-actions"><ChangeClient entry={entry} onChange={() => setChanging(true)} /></div>
    </section>
  );
}

/**
 * Signing in to an app the person already has. A Google app asks about its content first when that is not settled for the
 * AI that answers now: at once where signing in is all there is to do, else after the click.
 */
function SignInAgain(props: PageProps & { readonly asksAtOnce?: boolean; readonly quiet?: boolean }) {
  const { entry, live, busy, onSwitchAi, asksAtOnce = false, quiet = false } = props;
  const t = useWebT();
  const { ai, askFirst } = useGoogleAi(entry.id);
  const [asking, setAsking] = useState(asksAtOnce);
  const [changing, setChanging] = useState(false);
  if (changing) return <GoogleSetup {...props} onBack={() => setChanging(false)} />;
  const asks = entry.isGoogle && askFirst;
  if (asks && asking) {
    return (
      <section className="ac-block">
        <GoogleConsent entry={entry} ai={ai} onSwitchAi={onSwitchAi} disabled={!live || busy} agreeLabel="appConnections.google.connect" onAgree={() => void connectApp(entry, { agreedTo: ai })} onCancel={asksAtOnce ? () => showApp(null) : () => setAsking(false)} />
        <div className="ac-block-actions"><ChangeClient entry={entry} onChange={() => setChanging(true)} /></div>
      </section>
    );
  }
  return (
    <div className={quiet ? "ac-block-actions" : "ac-block-actions ac-relogin-actions"}>
      <Button variant={quiet ? "outline" : "default"} disabled={!live || busy} {...(quiet ? { "data-app-relogin": "" } : { "data-app-primary": "" })} onClick={() => { if (asks) setAsking(true); else void connectApp(entry, { ai }); }}>
        {t("appConnections.action.signInAgain")}
      </Button>
      {quiet ? null : <ChangeClient entry={entry} onChange={() => setChanging(true)} />}
    </div>
  );
}

/** A connected Google app after the person switched to another AI, account or plan. */
function GoogleAskAgain({ entry, live, onSwitchAi }: Pick<PageProps, "entry" | "live" | "onSwitchAi">) {
  const t = useWebT();
  const { ai, askAgain } = useGoogleAi(entry.id);
  if (!askAgain) return null;
  return (
    <section className="ac-block" data-app-ask-again="">
      {ai.blocked === null ? <p className="ac-block-body">{t("appConnections.google.changed")}</p> : null}
      <GoogleConsent entry={entry} ai={ai} onSwitchAi={onSwitchAi} disabled={!live} agreeLabel="appConnections.google.confirm" onAgree={() => void confirmAi(entry, ai)} onCancel={() => showApp(null)} />
    </section>
  );
}

/** `onBack` returns to the saved client; null when none is saved yet. */
function GoogleSetup({ entry, entries, live, busy, onSwitchAi, onBack }: PageProps & { readonly onBack: (() => void) | null }) {
  const t = useWebT();
  const idField = useId();
  const secretField = useId();
  const errorId = useId();
  const [clientId, setClientId] = useState("");
  const [clientSecret, setClientSecret] = useState("");
  const [checked, setChecked] = useState(false);
  const { ai } = useGoogleAi(entry.id);
  const formProps = useImeSafeFormProps();
  const idWrong = checked && !isGoogleClientId(clientId);
  const secretMissing = checked && clientSecret.trim() === "";
  const start = () => {
    setChecked(true);
    if (!isGoogleClientId(clientId) || clientSecret.trim() === "") return;
    // One Google client signs in to every Google app, so it is saved for all that still need one. Replacing it also
    // replaces it where nobody is signed in with it.
    const takes = (other: AppEntry) => other.needsClient || (onBack !== null && other.ownClient && other.state !== "connected");
    const appIds = [entry.presetId, ...entries.filter((other) => other.isGoogle && other.presetId !== entry.presetId && takes(other)).map((other) => other.presetId)];
    void connectApp(entry, { client: { clientId: clientId.trim(), clientSecret: clientSecret.trim(), appIds }, agreedTo: ai }).then(() => setClientSecret(""));
  };
  // Agreeing is its own button, so Enter in a field only checks what was pasted.
  const check = (event: FormEvent<HTMLFormElement>) => { event.preventDefault(); setChecked(true); };
  // A key that would be refused is not worth making.
  if (ai.blocked !== null) return <section className="ac-block"><GoogleConsent entry={entry} ai={ai} onSwitchAi={onSwitchAi} disabled={!live} agreeLabel="appConnections.google.connect" onAgree={() => undefined} onCancel={onBack ?? (() => showApp(null))} /></section>;
  return (
    <section className="ac-block" data-app-google-setup="">
      <h3 className="ac-block-title">{t("appConnections.setup.title")}</h3>
      <p className="ac-block-body">{t("appConnections.setup.body")}</p>
      <ol className="ac-steps">
        <li>
          <span className="ac-step-title">{t("appConnections.setup.step1")}</span>
          <span className="ac-step-body">{t("appConnections.setup.step1Body")}</span>
          <Button variant="outline" data-app-google-console="" onClick={() => openLink(GOOGLE_SETUP_URL)}>{t("appConnections.setup.openGoogle")}</Button>
        </li>
        <li>
          <span className="ac-step-title">{t("appConnections.setup.step2")}</span>
          <span className="ac-step-body">{t("appConnections.setup.step2Body")}</span>
        </li>
        <li>
          <span className="ac-step-title">{t("appConnections.setup.step3")}</span>
          <form className="ac-form" noValidate onSubmit={check} {...formProps}>
            <label htmlFor={idField}>{t("appConnections.setup.clientId")}</label>
            <Input id={idField} value={clientId} autoComplete="off" spellCheck={false} data-app-client-id="" aria-invalid={idWrong} {...(idWrong ? { "aria-describedby": errorId } : {})} onChange={(event) => setClientId(event.target.value)} />
            {idWrong ? <p id={errorId} className="ac-field-error" role="alert">{t("appConnections.setup.clientIdWrong")}</p> : null}
            <label htmlFor={secretField}>{t("appConnections.setup.clientSecret")}</label>
            <Input id={secretField} type="password" value={clientSecret} autoComplete="off" data-app-client-secret="" aria-invalid={secretMissing} onChange={(event) => setClientSecret(event.target.value)} />
            {secretMissing ? <p className="ac-field-error" role="alert">{t("appConnections.setup.clientSecretMissing")}</p> : null}
            <p className="ac-block-note">{t("appConnections.setup.stored")}</p>
          </form>
        </li>
      </ol>
      <p className="ac-block-note" data-app-weekly="">{t("appConnections.setup.weekly")}</p>
      <GoogleConsent entry={entry} ai={ai} onSwitchAi={onSwitchAi} disabled={!live || busy} agreeLabel="appConnections.google.connect" onAgree={start} onCancel={onBack ?? (() => showApp(null))} />
    </section>
  );
}
