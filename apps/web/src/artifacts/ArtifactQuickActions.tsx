import { useState } from "react";
import type { ArtifactRecord, MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { useWebT } from "../i18n/index.ts";
import { deleteArtifact, getArtifact, readArtifactText, renameArtifact, setArtifactStarred } from "./api.ts";
import { artifactFilename } from "./artifactDownload.ts";
import { openInArtifacts } from "./navigation.ts";
import { ArtifactMoreIcon } from "./ArtifactIcons.tsx";
import "./artifacts.css";

export function ArtifactQuickActions({ client, artifact, machine }: { readonly client: HostClient; readonly artifact: ArtifactRecord; readonly machine: MachineRef | null }) {
  const t = useWebT();
  const [draft, setDraft] = useState<string | null>(null);
  const [confirm, setConfirm] = useState(false);
  const [versionCount, setVersionCount] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [copied, setCopied] = useState(false);
  const ref = { artifactId: artifact.artifactId, machine };
  const prepareDelete = async () => {
    setError(null);
    if (artifact.versionCount !== undefined) { setVersionCount(artifact.versionCount); setConfirm(true); return; }
    setBusy(true);
    const answer = await getArtifact(client, ref);
    setBusy(false);
    if (!answer.ok) { setError(answer.message); return; }
    setVersionCount(answer.value.versions.length);
    setConfirm(true);
  };
  const run = async (action: "rename" | "star" | "copy" | "download" | "delete") => {
    if (busy) return;
    const title = draft?.trim() ?? "";
    if (action === "rename" && (!title || [...title].length > 200 || /\p{Cc}/u.test(title))) { setError(t("artifacts.actions.invalidTitle")); return; }
    setBusy(true); setError(null);
    try {
      if (action === "copy" || action === "download") {
        const answer = await readArtifactText(client, ref, artifact.latestVersion);
        if (!answer.ok) { setError(answer.message); setBusy(false); return; }
        if (action === "copy") { await navigator.clipboard.writeText(answer.value.text); setCopied(true); }
        else { const url = URL.createObjectURL(new Blob([answer.value.text], { type: "text/plain;charset=utf-8" })); const link = document.createElement("a"); link.href = url; link.download = artifactFilename(artifact.kind, artifact.title); link.click(); URL.revokeObjectURL(url); }
      } else {
        const answer = action === "rename" ? await renameArtifact(client, ref, title)
          : action === "star" ? await setArtifactStarred(client, ref, !artifact.starred)
            : await deleteArtifact(client, ref, artifact.latestVersion, "ui-artifact-" + (globalThis.crypto?.randomUUID?.() ?? String(Date.now()) + Math.random()));
        if (!answer.ok) { setError(answer.message); setBusy(false); return; }
        setDraft(null); setConfirm(false);
      }
    } catch (cause) { setError(cause instanceof Error ? cause.message : String(cause)); }
    setBusy(false);
  };
  return <div className="artifact-quick-actions" data-artifact-quick-actions="">
    <details className="artifact-actions-menu">
      <summary className="artifact-action artifact-icon-action" aria-label={t("artifacts.actions.more")} data-tooltip={t("artifacts.actions.more")}><ArtifactMoreIcon /></summary>
      <div className="artifact-actions-menu-items">
        <button className="artifact-action" type="button" onClick={() => setDraft(artifact.title)}>{t("artifacts.actions.rename")}</button>
        <button className="artifact-action" type="button" disabled={busy} onClick={() => void run("star")}>{t(artifact.starred ? "artifacts.actions.unstar" : "artifacts.actions.star")}</button>
        <button className="artifact-action" type="button" disabled={busy} onClick={() => void run("copy")}>{t(copied ? "artifacts.actions.copied" : "artifacts.actions.copy")}</button>
        <button className="artifact-action" type="button" disabled={busy} onClick={() => void run("download")}>{t("artifacts.actions.download")}</button>
        <button className="artifact-action" type="button" onClick={() => openInArtifacts({ artifactId: artifact.artifactId, title: artifact.title, machine })}>{t("artifacts.actions.openStudio")}</button>
        <button className="artifact-action" type="button" disabled={busy} onClick={() => void prepareDelete()}>{t("artifacts.actions.delete")}</button>
        {draft !== null ? <form onSubmit={(event) => { event.preventDefault(); void run("rename"); }}>
          <input autoFocus aria-label={t("artifacts.actions.rename")} value={draft} onChange={(event) => setDraft(event.target.value)} onKeyDown={(event) => { if (event.key === "Escape") setDraft(null); }} />
          <button type="submit" disabled={busy}>{t("artifacts.actions.save")}</button>
          <button type="button" onClick={() => setDraft(null)}>{t("artifacts.actions.cancel")}</button>
        </form> : null}
        {confirm ? <div role="dialog" aria-label={t("artifacts.actions.delete")}>
          <p>{t("artifacts.actions.deleteConfirm", { title: artifact.title, count: versionCount ?? 0 })}</p>
          <p>{t("artifacts.actions.savedFilesRemain")}</p>
          <button type="button" onClick={() => setConfirm(false)}>{t("artifacts.actions.cancel")}</button>
          <button type="button" disabled={busy} onClick={() => void run("delete")}>{t("artifacts.actions.delete")}</button>
        </div> : null}
        {error ? <p role="alert">{error}</p> : null}
      </div>
    </details>
  </div>;
}
