// The model picker's setup strip: a provider that needs a step says so in one sentence, with one button under it, above its
// dimmed models (owner 2026-12-22). For this machine the button starts the sign-in or install and opens Settings >
// Providers, where the flow continues. For another machine it only opens that machine's Settings > Providers, so the person
// sees which machine changes before anything starts. A machine that can't be opened gets the reason and no button.
import "../i18n/groups/providers.ts";
import { useState } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { localizeHostError } from "../i18n/hostErrors";
import { useWebT } from "../i18n/index.ts";
import { useProviderCall } from "./context.tsx";
import { useMachineSetup, type MachineSetup } from "./machineSetup.ts";
import type { NeedsYou } from "./modelPickerStatus.tsx";
import { canOpenProviders } from "./navigation.ts";
import { INK, LINE, MUTED, text } from "./ui.tsx";
import { pickerNote, titleParts } from "./view.ts";
import type { ServerProviderEntry } from "./wire.ts";

type Translate = ReturnType<typeof useWebT>;

export function setupFirstLabel(t: Translate, need: NeedsYou | null, name: string, machine: string | null): string {
  if (machine === null) return t("providers.modelChip.needsYouFirst", { name });
  return t(need === "sign-in" ? "providers.modelChip.signInFirstOn" : "providers.modelChip.setUpFirstOn", { name, machine });
}

function setupSentence(t: Translate, need: NeedsYou, name: string, message: string | undefined, machine: string | null): string {
  if (need === "sign-in") return machine ? t("providers.modelChip.setupSignInOn", { name, machine }) : t("providers.modelChip.setupSignIn", { name });
  if (need === "install") return machine ? t("providers.modelChip.setupInstallOn", { name, machine }) : t("providers.modelChip.setupInstall", { name });
  if (message) return machine ? t("providers.modelChip.setupRepairReasonOn", { name, machine, message }) : t("providers.modelChip.setupRepairReason", { name, message });
  return machine ? t("providers.modelChip.setupRepairOn", { name, machine }) : t("providers.modelChip.setupRepair", { name });
}

function blockedSentence(t: Translate, setup: MachineSetup, need: NeedsYou, name: string): string | null {
  const machine = setup.name;
  if (machine === null) return t("providers.modelChip.remoteSetup");
  switch (setup.state) {
    case "ready": return null;
    case "offline": return need === "sign-in" ? t("providers.modelChip.offlineSignIn", { machine }) : t("providers.modelChip.offlineSetUp", { machine, name });
    case "unreachable": return t("providers.reconnectMachine", { machine });
    case "update_needed": return t("providers.modelChip.updateMachine", { machine });
    case "removed": return t("app.executionMachine.removedReason", { machine });
    case "host_outdated": return t("providers.port.hostOutdated", { machine });
  }
}

/** Above a provider's models: the step it needs, or why it may list fewer models than it has. */
export function ModelPickerNotice({ need, inFavorites, ...rest }: Omit<SetupProps, "need"> & { readonly need: NeedsYou | null; readonly inFavorites: boolean }) {
  const t = useWebT();
  if (need) return <ModelPickerSetup need={need} {...rest} />;
  const note = inFavorites ? null : pickerNote(rest.entry);
  return note === null ? null : (
    <div data-model-note="" role="status" style={{ display: "flex", flexDirection: "column", alignItems: "flex-start", gap: 4, paddingBottom: 8, paddingInline: 8, ...text(12, MUTED) }}>
      <span style={{ overflowWrap: "anywhere" }}>{note}</span>
      {!rest.remote && canOpenProviders() ? (
        <button type="button" data-model-note-action="" onClick={rest.onOpen} style={{ all: "unset", cursor: "pointer", textDecoration: "underline", ...text(12, INK, 500) }}>
          {t("providers.modelChip.openProviders")}
        </button>
      ) : null}
    </div>
  );
}

interface SetupProps {
  readonly entry: ServerProviderEntry;
  readonly need: NeedsYou;
  /** The machine this picker's providers belong to; null for this machine. */
  readonly machine: MachineRef | null;
  /** The list came from another machine, named or not. */
  readonly remote: boolean;
  /** Closes the picker and opens Settings > Providers on this provider. */
  readonly onOpen: () => void;
}

export function ModelPickerSetup({ entry, need, machine, remote, onOpen }: SetupProps) {
  const t = useWebT();
  const call = useProviderCall();
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const name = titleParts(entry).name;
  const can = need === "sign-in" ? entry.setup?.canAuthenticate !== false : entry.setup?.canInstall === true;
  const setup = useMachineSetup(machine, !can ? "open" : need === "sign-in" ? "sign-in" : "install");
  const blocked = !canOpenProviders() ? t("providers.modelChip.setupMainWindow", { name })
    : setup !== null ? blockedSentence(t, setup, need, name)
    : remote ? t("providers.modelChip.remoteSetup") : null;
  const there = setup?.name ?? null;
  const action = there !== null
    ? t(!can ? "providers.modelChip.openOn" : need === "sign-in" ? "providers.modelChip.signInOn" : "providers.modelChip.setUpOn", { machine: there })
    : t(!can ? "providers.modelChip.openProviders" : need === "sign-in" ? "providers.auth.signIn" : need === "install" ? "providers.action.install" : "providers.action.reinstall");
  const start = async () => {
    if (setup !== null || !can) { onOpen(); return; }
    setBusy(true); setFailure(null);
    const problem = await call(need === "sign-in" ? "providerAuth.start" : "providerInstall.start", { instanceId: entry.instanceId })
      .then(() => null, (e: unknown) => (e instanceof Error ? e.message : String(e)));
    setBusy(false);
    if (problem === null) onOpen();
    else setFailure(problem);
  };
  const asideGuidance =
    entry.driver === "aside" && (need === "sign-in" || need === "install") && !can && entry.probe.message
      ? localizeHostError(entry.probe.message)
      : null;
  return (
    <>
      <div data-needs-you={entry.instanceId} style={{ alignItems: "flex-start", display: "flex", flexDirection: "column", gap: 6, paddingBottom: 10, paddingInline: 8 }}>
        <div data-needs-you-copy="" style={{ ...text(12, MUTED), display: "-webkit-box", overflow: "hidden", overflowWrap: "anywhere", WebkitBoxOrient: "vertical", WebkitLineClamp: blocked === null && asideGuidance === null ? 2 : 3 }}>
          {blocked ?? asideGuidance ?? setupSentence(t, need, name, entry.probe.message ?? undefined, there)}
        </div>
        {blocked === null ? (
          <button type="button" data-needs-you-action="" disabled={busy} onClick={() => void start()}
            style={{ all: "unset", alignItems: "center", backgroundColor: INK, borderRadius: "calc(var(--radius-control) - 2px)", boxSizing: "border-box", cursor: busy ? "default" : "pointer", display: "flex", gap: 6, height: 28, maxWidth: "100%", opacity: busy ? 0.6 : 1, paddingInline: 12, ...text(12, "var(--goat2-primary-ink, #FFFFFF)", 600) }}>
            <span style={{ minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{action}</span>
            <svg width="12" height="12" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
              <path d="M5 12h14M13 6l6 6-6 6" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
            </svg>
          </button>
        ) : null}
        {failure ? <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>{localizeHostError(failure)}</div> : null}
      </div>
      <div style={{ backgroundColor: LINE, flexShrink: 0, height: 1, marginBottom: 4, marginInline: 8 }} />
    </>
  );
}
