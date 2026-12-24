// What the check says about the picked account, with the one or two things a person can do about it.
import { useEffect, useState, type ReactNode } from "react";
import { Button } from "../components/ui/button.tsx";
import { Spinner } from "../components/ui/spinner.tsx";
import type { HostClient } from "../host/client.ts";
import { useWebT } from "../i18n/index.ts";
import { openExternalUrl } from "../surfaces.shell.ts";
import { forgetCloudRefusals } from "./cloudAgentClient.ts";
import { checkKey, runCloudCheck, type CloudCheck, type CloudCheckout } from "./cloudCheck.ts";
import { changeCloudDraft, pickCloudTarget, useCloudDraft } from "./cloudDraftStore.ts";
import type { GateAction } from "./cloudGate.ts";
import { cloudProviderMeta } from "./cloudProviders.ts";
import { forgetOpenStarts } from "./cloudStartKeys.ts";
import { switchRows, type CloudTarget, type MachineOverview } from "./cloudTargets.ts";
import "../i18n/groups/cloudAgents.ts";

function Note({ state, title, help, children }: { readonly state: string; readonly title: ReactNode; readonly help?: ReactNode; readonly children?: ReactNode }) {
  return (
    <div role="status" data-cloud-gate={state} className="flex flex-col gap-2 rounded-lg bg-(--surface-code-well) px-3 py-2.5">
      <div className="flex min-w-0 flex-col gap-0.5">
        <span className="wrap-anywhere font-semibold text-[13px] text-foreground leading-[18px]">{title}</span>
        {help ? <span className="wrap-anywhere text-muted-foreground text-xs leading-[17px]">{help}</span> : null}
      </div>
      {children ? <div className="flex flex-wrap gap-1.5 empty:hidden">{children}</div> : null}
    </div>
  );
}

export function CloudGateNote({ client, target, checkout, accounts, check, checking }: {
  readonly client: HostClient;
  readonly target: CloudTarget;
  readonly checkout: CloudCheckout | null;
  readonly accounts: ReadonlyArray<MachineOverview>;
  readonly check: CloudCheck | null;
  readonly checking: boolean;
}) {
  const t = useWebT();
  const draft = useCloudDraft();
  const provider = cloudProviderMeta(target.providerId).label;
  const [visited, setVisited] = useState(false);
  const again = (refresh: boolean) => { if (checkout) void runCloudCheck(client, target, checkout, refresh); };
  // ratchet-allow react-effect-hooks -- after a visit to the provider's page, coming back to the window asks again: the person may have fixed it there.
  useEffect(() => {
    if (!visited) return;
    const back = () => {
      setVisited(false);
      void forgetCloudRefusals(client, { providerId: target.providerId, providerInstanceId: target.providerInstanceId }, target.machine).then(() => again(false));
    };
    window.addEventListener("focus", back);
    return () => window.removeEventListener("focus", back);
  }, [visited, client]);

  if (draft.openStart) {
    return <Note state="open-start" title={t("cloudAgents.openStart.title")} help={t("cloudAgents.openStart.help")}>
      <Button size="xs" variant="outline" data-cloud-start-another="" onClick={() => { forgetOpenStarts(); changeCloudDraft({ openStart: false }); }}>{t("cloudAgents.openStart.another")}</Button>
    </Note>;
  }
  if (checkout === null) return <Note state="no-project" title={t("cloudAgents.gate.noProject")} help={t("cloudAgents.gate.noProjectHelp")} />;
  if (draft.withoutRepository) {
    return <Note state="without-repository" title={t("cloudAgents.gate.without")} help={t("cloudAgents.gate.noProjectHelp")}>
      <Button size="xs" variant="outline" onClick={() => changeCloudDraft({ withoutRepository: false })}>{t("cloudAgents.gate.useRepository")}</Button>
    </Note>;
  }
  if (checking || !check) {
    return <Note state="checking" title={<span className="inline-flex items-center gap-1.5"><Spinner aria-hidden="true" className="size-3" />{t("cloudAgents.gate.checking", { provider })}</span>} />;
  }
  if (!check.gate) {
    return <Note state="failed" title={t("cloudAgents.gate.failed")} help={check.message}>
      <Button size="xs" variant="outline" onClick={() => again(true)}>{t("cloudAgents.gate.checkAgain")}</Button>
    </Note>;
  }
  const { gate } = check;
  const accepted = draft.startAnyway === checkKey(target, checkout);
  const elsewhere = gate.verdict === "handoff" && !checkout.fromFolder;
  const switches = gate.verdict === "start" ? [] : switchRows(accounts, target.machine, check.alternatives);
  const label: Readonly<Record<GateAction, string>> = {
    open_page: t("cloudAgents.gate.openPage", { provider }), check_again: t("cloudAgents.gate.checkAgain"),
    without_repository: t("cloudAgents.gate.startWithout"), start_anyway: t(accepted ? "cloudAgents.gate.startAnywayUndo" : "cloudAgents.gate.startAnyway"),
  };
  const act = (action: GateAction) => {
    if (action === "check_again") again(true);
    else if (action === "without_repository") changeCloudDraft({ withoutRepository: true });
    else if (action === "start_anyway") changeCloudDraft({ startAnyway: accepted ? null : check.key });
    else if (gate.pageUrl) { setVisited(true); void openExternalUrl(gate.pageUrl); }
  };
  const repository = [gate.repository, check.repo?.branch].filter(Boolean).join(" · ");
  const seen = check.visibility === "public" ? t("cloudAgents.gate.public") : check.visibility === "private" ? t("cloudAgents.gate.private") : null;
  return (
    <Note state={accepted ? "accepted" : gate.verdict}
      title={t(accepted ? "cloudAgents.gate.accepted" : gate.title, { provider })}
      help={<>
        {gate.help && !accepted ? <span className="block">{t(elsewhere ? "cloudAgents.gate.branchElsewhereHelp" : gate.help, { provider })}</span> : null}
        {repository ? <span className="block" data-cloud-repository="">{[repository, seen].filter(Boolean).join(" · ")}</span> : null}
      </>}>
      {gate.actions.map((action) => (
        <Button key={action} size="xs" variant="outline" data-cloud-gate-action={action} onClick={() => act(action)}>{label[action]}</Button>
      ))}
      {switches.map(({ row, missing }) => (
        <Button key={row.key} size="xs" variant="outline" data-cloud-switch={row.target.providerInstanceId} title={missing.length > 0 ? t("cloudAgents.gate.misses", { repositories: missing.join(", ") }) : undefined}
          onClick={() => pickCloudTarget(row.target)}>
          {t("cloudAgents.gate.switchTo", { account: row.account })}
        </Button>
      ))}
    </Note>
  );
}
