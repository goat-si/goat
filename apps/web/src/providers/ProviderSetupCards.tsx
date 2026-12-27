// What a provider needs before it can run: the repair card, the install card and the install progress (board 2LEU-2).
import "../i18n/groups/providers.ts";
import { useState } from "react";
import { localizeHostError } from "../i18n/hostErrors";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { Button, Chevron, INK, LinkButton, MUTED, Section, text } from "./ui.tsx";
import { isNonReinstallableFailure, titleParts } from "./view.ts";
import type { ServerProviderEntry } from "./wire.ts";

/** Board 2LEU-2: the provider cannot start. */
export function RepairCard({ e, onReinstall, busy }: { e: ServerProviderEntry; onReinstall: (() => void) | null; busy: boolean }) {
  const tr = useWebT();
  const [open, setOpen] = useState(false);
  const name = titleParts(e).name;
  const skipReinstall = isNonReinstallableFailure(e.probe.message);
  return (
    <div role="group" aria-label={tr("providers.state.needsRepair")} style={{ borderRadius: "var(--radius-control)", boxShadow: "var(--goat2-danger-border, #F2C9C9) 0px 0px 0px 1px inset", display: "flex", flexDirection: "column", gap: 10, marginTop: 10, padding: 14 }}>
      <div style={text(14, INK, 600)}>{e.probe.message ? tr("providers.repair.cantStartReason", { name, reason: lower(e.probe.message) }) : tr("providers.repair.cantStart", { name })}</div>
      {skipReinstall ? null : (
        <>
          <div style={text(13, MUTED)}>{onReinstall ? tr("providers.repair.reinstallNote") : tr("providers.repair.reinstallManual", { name })}</div>
          {onReinstall ? <div style={{ display: "flex", gap: 8 }}><Button primary onClick={onReinstall} disabled={busy}>{tr("providers.action.reinstall")}</Button></div> : null}
        </>
      )}
      {e.probe.message ? (
        <>
          <LinkButton onClick={() => setOpen((o) => !o)} expanded={open}><Chevron open={open} /><span style={text(12, MUTED, 500)}>{tr("providers.repair.showFailure")}</span></LinkButton>
          {open ? <pre style={{ margin: 0, whiteSpace: "pre-wrap", ...text(12, MUTED), fontFamily: "ui-monospace, Menlo, monospace" }}>{e.probe.message}</pre> : null}
        </>
      ) : null}
    </div>
  );
}

const lower = (s: string) => { const t = s.replace(/\.$/, ""); return t.charAt(0).toLowerCase() + t.slice(1) + "."; };

export function InstallCard({ e, onInstall, busy }: { e: ServerProviderEntry; onInstall: (() => void) | null; busy: boolean }) {
  const tr = useWebT();
  const name = titleParts(e).name;
  const note = onInstall
    ? tr("providers.install.auto", { name })
    : e.driver === "aside" && e.probe.message
      ? localizeHostError(e.probe.message)
      : tr("providers.install.manual", { name });
  return (
    <div role="group" aria-label={tr("providers.badge.notInstalled")} style={{ borderRadius: "var(--radius-control)", boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset", display: "flex", flexDirection: "column", gap: 10, marginTop: 10, padding: 14 }}>
      <div style={text(14, INK, 600)}>{tr("providers.install.notInstalled", { name })}</div>
      <div style={text(13, MUTED)}>{note}</div>
      {onInstall ? <div style={{ display: "flex", gap: 8 }}><Button primary onClick={onInstall} disabled={busy}>{tr("providers.action.install")}</Button></div> : null}
    </div>
  );
}

export function InstallProgress({ e, onCancel, onRetry }: { e: ServerProviderEntry; onCancel: () => void; onRetry: () => void }) {
  const tr = useWebT();
  const i = e.install; if (!i) return null;
  const name = titleParts(e).name;
  const pct = i.totalBytes ? Math.min(100, Math.round((i.downloadedBytes / i.totalBytes) * 100)) : null;
  // Shown while downloading, extracting or verifying (failed shows its message instead).
  const step: readonly [WebTranslationKey, WebTranslationKey] = i.phase === "downloading" ? ["providers.install.downloading", "providers.install.downloadingPercent"]
    : i.phase === "extracting" ? ["providers.install.unpacking", "providers.install.unpackingPercent"] : ["providers.install.verifying", "providers.install.verifyingPercent"];
  const target = name + (i.version ? " " + i.version : "");
  const reinstall = e.probe.installed;
  return (
    <Section title={i.phase === "failed" ? tr("providers.action.install") : reinstall ? tr("providers.install.reinstalling") : tr("providers.state.installing")}>
      <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
        <div style={text(13)}>{i.phase === "failed" ? (i.message ?? tr("providers.install.failed", { name })) : pct === null ? tr(step[0], { name: target }) : tr(step[1], { name: target, percent: pct })}</div>
        {i.phase !== "failed" ? (
          <div role="progressbar" aria-valuenow={pct ?? undefined} aria-valuemin={0} aria-valuemax={100} style={{ backgroundColor: "var(--goat2-input-bg, #EDEDED)", borderRadius: 99, height: 4 }}>
            <div style={{ backgroundColor: INK, borderRadius: 99, height: 4, width: `${pct ?? 0}%` }} />
          </div>
        ) : null}
        <div style={{ display: "flex" }}>{i.phase === "failed" ? <Button onClick={onRetry}>{tr("providers.action.retry")}</Button> : <Button onClick={onCancel}>{tr("providers.action.cancel")}</Button>}</div>
      </div>
    </Section>
  );
}
