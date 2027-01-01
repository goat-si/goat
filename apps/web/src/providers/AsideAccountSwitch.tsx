// Settings > Providers > Aside: the account in use is signed out and another one is signed in, so one click takes that one.
// GOAT never switches by itself. Another Aside account is another browser, with its own sign-ins.
import "../i18n/groups/providers.ts";
import { useWebT } from "../i18n/index.ts";
import { useSettingsMachineScope } from "../settings/settingsScope.tsx";
import { invalidateAsideDiagnostics, useAsideDiagnostics } from "./asideDiagnosticsStore.ts";
import { useAction, useProviderCall, useProvidersMachine } from "./context.tsx";
import { wireInstance } from "./providerInstance.ts";
import { Button, ErrorLine, MUTED, text } from "./ui.tsx";
import { warningNote } from "./view.ts";
import type { ServerProviderEntry } from "./wire.ts";

/** `u0:<profile>`, `u0` and `0` name the same account. */
const accountId = (selector: string) => (selector.split(":")[0] ?? "").trim().replace(/^u/i, "");

/** What the last check said, with the step that helps. */
export function ProviderWarning({ e }: { e: ServerProviderEntry }) {
  const note = warningNote(e);
  return note ? (
    <>
      <div data-provider-warning-note="" role="status" style={{ marginTop: 10, ...text(13, MUTED) }}>{note}</div>
      <AsideAccountSwitch e={e} />
    </>
  ) : null;
}

function AsideAccountSwitch({ e }: { e: ServerProviderEntry }) {
  const tr = useWebT();
  const call = useProviderCall();
  const act = useAction();
  const scope = useSettingsMachineScope()?.scope;
  const ownMachine = useProvidersMachine()?.nodeId ?? null;
  const machine = scope?.kind === "environment" && !scope.isLocal ? (scope.remoteMachine?.nodeId ?? null) : ownMachine;
  const signedOut = e.driver === "aside"
    ? /^This Aside account is signed out(?: \((u\d+)\))?, but another/.exec(e.probe.message ?? "") : null;
  // Each check asks again: the accounts of an earlier one may have signed in or out since.
  const { snapshot } = useAsideDiagnostics(e.instanceId, machine, e.probe.checkedAt, signedOut !== null);
  const data = snapshot.status === "ready" ? snapshot.data : null;
  const used = signedOut?.[1] ?? data?.config.account ?? data?.accounts.find((a) => a.active)?.selector;
  if (!signedOut || !data || used === undefined) return null;
  const others = data.accounts.filter((a) => a.hasSession && accountId(a.selector) !== accountId(used));
  const choose = (selector: string) => act.run("aside-account", async () => {
    await call("goat2.setProviderInstance", { ...wireInstance(e, {}), config: { asideAccount: selector } });
    invalidateAsideDiagnostics(e.instanceId);
  });
  return (
    <div data-aside-account-switch="" style={{ display: "flex", flexWrap: "wrap", gap: 8, marginTop: 10 }}>
      {others.map((a) => (
        <Button key={a.selector} primary disabled={act.busy !== null} onClick={() => void choose(a.selector)}>
          {tr("providers.aside.diagnostics.applySelection", { value: a.label === a.selector ? a.selector : a.label + " (" + a.selector + ")" })}
        </Button>
      ))}
      <ErrorLine error={act.error} />
    </div>
  );
}
