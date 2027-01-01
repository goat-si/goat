// Settings > Providers > Aside: what keeps GOAT's tools from Aside's agent, and the key that connects them.
import { useState } from "react";
import { useCopyFeedback, writeClipboardText } from "../bot-home/useCopyFeedback.ts";
import "../i18n/groups/providers.ts";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { confirmDialog } from "../surfaces.ts";
import { uiTimeLocale } from "../timestampFormat.ts";
import { MONO_VALUE, useAsideMachineId } from "./AsideDiagnosticsPanel.tsx";
import { cancelAsideGoatTools, connectAsideGoatTools, copyAsideKey, revokeAsideKey, showAside, useAsideGoatTools } from "./asideDiagnosticsStore.ts";
import { waitingAsideKey } from "./asideGoatToolsState.ts";
import { Button, ErrorLine, FAINT, INK, MUTED, Row, Section, text } from "./ui.tsx";

// Another machine may run a newer GOAT and answer with a state this one does not know.
const PROBLEMS: Partial<Record<string, WebTranslationKey>> = {
  missing: "providers.aside.goatTools.missing",
  off: "providers.aside.goatTools.off",
  no_tools: "providers.aside.goatTools.noTools",
  other_goat: "providers.aside.goatTools.otherGoat",
  wrong_address: "providers.aside.goatTools.wrongAddress",
  wrong_account: "providers.aside.goatTools.wrongAccount",
  key_refused: "providers.aside.goatTools.keyRefused",
  key_ends_soon: "providers.aside.goatTools.keyEndsSoon",
  key_used: "providers.aside.goatTools.keyInUse",
};
// Aside has the entry already, and only its key changes.
const HAS_ENTRY = ["connected", "no_tools", "key_refused", "key_ends_soon"];
const NEEDS_KEY = ["missing", "other_goat", "no_tools", "key_refused", "key_ends_soon"];

// The words on Aside's own screen, which Aside shows in English.
const HELP = "https://docs.aside.com/help/connectors-and-skills#add-a-custom-mcp-server";
const ASIDE = { name: "Server name", url: "Server URL", path: "Settings > Capabilities > MCPs", add: "Add connector", transport: "Remote HTTPS", headers: "HTTP headers", done: "Add" };

function CopyRow({ label, shown, copy }: { readonly label: string; readonly shown: string; readonly copy: () => Promise<void> }) {
  const tr = useWebT();
  const { state, run } = useCopyFeedback();
  const action = tr(state === "copied" ? "providers.aside.goatTools.copied" : "providers.aside.goatTools.copy");
  return (
    <Row label={label} actions={<Button label={`${action}: ${label}`} onClick={() => run(copy)}>{action}</Button>}>
      <code style={MONO_VALUE}>{shown}</code>
    </Row>
  );
}

/** Shows the section to a person who pressed something in Details, which is far below it. */
function showSection(): void {
  setTimeout(() => {
    const section = document.querySelector<HTMLElement>("[data-aside-goat-tools]");
    section?.scrollIntoView?.({ block: "nearest" });
    section?.focus({ preventScroll: true });
  }, 0);
}

export function AsideGoatToolsSection({ instanceId, config }: { readonly instanceId: string; readonly config: readonly string[] }) {
  const tr = useWebT();
  const machineId = useAsideMachineId();
  const tools = useAsideGoatTools(instanceId, machineId, [...config].sort().join(","));
  const { state, address, canShow, made, step, key } = tools;
  const waiting = waitingAsideKey(tools);
  const needsKey = state !== null && NEEDS_KEY.includes(state);
  const problem = state && !(waiting && needsKey) ? PROBLEMS[state] : undefined;
  if (!problem && !made && !waiting && step !== "done" && step !== "used") return null;
  const say = (words: string) => <span role="status" style={text(13, INK)}>{words}</span>;
  const hasEntry = state !== null && HAS_ENTRY.includes(state);
  const name = state === "other_goat" ? "goat-2" : "goat";
  return (
    <div data-aside-goat-tools="" tabIndex={-1} style={{ outline: "none", scrollMarginTop: 16 }}>
      <Section title={tr("providers.aside.goatTools")}>
        {step === "done" ? say(tr("providers.aside.goatTools.done")) : problem ? say(tr(problem, { address: address ?? "" })) : null}
        {waiting ? say(tr("providers.aside.goatTools.keyWaiting", { time: waiting.endsAt.toLocaleTimeString(uiTimeLocale(), { timeStyle: "short" }) })) : null}
        {step === "closed" || step === "failed" || step === "used" ? say(tr(`providers.aside.goatTools.${step}`)) : null}
        {state === "key_used" ? <AsideKeyRows instanceId={instanceId} config={config} /> : null}
        {made ? (
          <>
            <span style={text(13, INK)}>{tr(hasEntry ? "providers.aside.goatTools.stepsEdit" : "providers.aside.goatTools.steps", ASIDE)}</span>
            {made.account ? <span style={text(13, INK)}>{tr("providers.aside.goatTools.inAccount", { account: made.account })}</span> : null}
            {hasEntry ? null : (
              <>
                <CopyRow label={ASIDE.name} shown={name} copy={() => writeClipboardText(name)} />
                <CopyRow label={ASIDE.url} shown={address ?? ""} copy={() => writeClipboardText(address ?? "")} />
              </>
            )}
            <CopyRow label={ASIDE.headers} shown="Authorization=Bearer ••••••••" copy={() => copyAsideKey(made.header)} />
            <span style={text(12, MUTED)}>{tr(hasEntry ? "providers.aside.goatTools.secretEdit" : "providers.aside.goatTools.secret")}</span>
            <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8 }}>
              {canShow ? <Button primary onClick={() => void showAside(key)}>{tr("providers.aside.goatTools.show")}</Button> : null}
              <Button onClick={() => void cancelAsideGoatTools(key)}>{tr("providers.aside.goatTools.cancel")}</Button>
              <a href={HELP} target="_blank" rel="noreferrer" style={text(12, MUTED)}>{tr("providers.aside.goatTools.help")}</a>
            </div>
          </>
        ) : (needsKey || waiting) && step !== "done" ? (
          machineId ? (
            <span style={text(12, MUTED)}>{tr("providers.aside.goatTools.elsewhere")}</span>
          ) : (
            <div style={{ display: "flex" }}>
              <Button primary={!waiting} disabled={step === "making"} onClick={() => void connectAsideGoatTools(key)}>{tr(hasEntry || waiting ? "providers.aside.goatTools.newKey" : "providers.aside.goatTools.connect")}</Button>
            </div>
          )
        ) : null}
      </Section>
    </div>
  );
}

/** That GOAT's tools are listed, in Details. The entry may have a key made by hand, so without a used key of its own the page
 *  only offers a new one. */
export function AsideToolsListedRow({ instanceId, config }: { readonly instanceId: string; readonly config: readonly string[] }) {
  const tr = useWebT();
  const machineId = useAsideMachineId();
  const tools = useAsideGoatTools(instanceId, machineId, [...config].sort().join(","));
  if (tools.state !== "connected") return null;
  const offersKey = !machineId && !tools.made && !waitingAsideKey(tools) && !tools.keys.some(({ isOwn }) => isOwn);
  const { step } = tools;
  return (
    <Row
      label={tr("providers.aside.goatTools")}
      actions={offersKey ? <Button disabled={tools.step === "making"} onClick={() => void connectAsideGoatTools(tools.key).then(showSection)}>{tr("providers.aside.goatTools.newKey")}</Button> : undefined}
    >
      <span style={text(12, FAINT)}>{tr("providers.aside.goatTools.connected")}</span>
      {offersKey && (step === "failed" || step === "closed") ? <ErrorLine error={tr(`providers.aside.goatTools.${step}`)} /> : null}
    </Row>
  );
}

/** The keys Aside has for this GOAT, in Details. One of another account is here when no other provider has that account. */
export function AsideKeyRows({ instanceId, config }: { readonly instanceId: string; readonly config: readonly string[] }) {
  const tr = useWebT();
  const { keys, key } = useAsideGoatTools(instanceId, useAsideMachineId(), [...config].sort().join(","));
  const [hasFailed, setHasFailed] = useState(false);
  const day = (iso: string | null) => (iso ? new Date(iso).toLocaleDateString(uiTimeLocale(), { dateStyle: "medium" }) : "");
  const label = (account: string | null, isOwn: boolean) => {
    if (isOwn) return tr("providers.aside.goatTools.key");
    if (!account) return tr("providers.aside.goatTools.keyNoAccount");
    // The host names the provider where an API token hides the account.
    const provider = account.startsWith("provider:") ? account.slice("provider:".length) : null;
    return provider ? tr("providers.aside.goatTools.keyOldToken", { provider }) : tr("providers.aside.goatTools.keyOther", { account });
  };
  const revoke = async (id: string) => {
    const isSure = await confirmDialog(tr("providers.aside.goatTools.revokeConfirm"), { variant: "destructive", initialFocus: "cancel" });
    if (!isSure) return;
    const isGone = await revokeAsideKey(key, id);
    setHasFailed(!isGone);
    // The section now offers a new key.
    if (isGone) showSection();
  };
  return (
    <>
      {keys.map(({ id, account, isOwn, createdAt, expiresAt, lastUsedAt }) => (
        <Row key={id} label={label(account, isOwn)} actions={<Button danger onClick={() => void revoke(id)}>{tr("providers.aside.folderGrants.revoke")}</Button>}>
          <span style={text(12, MUTED)}>
            {tr(lastUsedAt ? "providers.aside.goatTools.keyUsed" : "providers.aside.goatTools.keyUnused", { made: day(createdAt), used: day(lastUsedAt), ends: day(expiresAt) })}
          </span>
        </Row>
      ))}
      {hasFailed ? <ErrorLine error={tr("providers.aside.goatTools.revokeFailed")} /> : null}
    </>
  );
}
