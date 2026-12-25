import { useRef, useState, type CSSProperties } from "react";
import type { ArtifactRecord, MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { useWebT } from "../i18n/index.ts";
import { deleteArtifact, getArtifact, readArtifactText, renameArtifact, setArtifactArchived, setArtifactPurpose, setArtifactStarred, useArtifactsFeed } from "./api.ts";
import { servesArtifactLibrary } from "../host/artifacts.ts";
import { artifactFilename } from "./artifactDownload.ts";
import { openInArtifacts } from "./navigation.ts";
import { ArtifactMoreIcon } from "./ArtifactIcons.tsx";
import "./artifacts.css";
import { ARTIFACT_PURPOSES, purposeName } from "./library/libraryNames.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";

export function ArtifactQuickActions({ client, artifact, machine, confirmDelete }: { readonly client: HostClient; readonly artifact: ArtifactRecord; readonly machine: MachineRef | null; readonly confirmDelete: (message: string, options: { variant: "destructive"; initialFocus: "cancel" }) => Promise<boolean> }) {
  const imeForm = useImeSafeFormProps();
  const t = useWebT();
  const canArchive = servesArtifactLibrary(useArtifactsFeed(client), machine);
  const [draft, setDraft] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [copied, setCopied] = useState(false);
  const [open, setOpen] = useState(false);
  const [place, setPlace] = useState<CSSProperties | null>(null);
  const details = useRef<HTMLDetailsElement | null>(null);
  const ref = { artifactId: artifact.artifactId, machine };
  /** Open or close the menu. Open, it is placed against the viewport (fixed), below the button or above it when the
   * space below is short, so the scrolling list it sits in never clips it. */
  const toggle = (next: boolean) => {
    setOpen(next);
    if (details.current) details.current.open = next;
    if (!next) { setDraft(null); setError(null); setPlace(null); return; }
    const box = details.current?.querySelector("summary")?.getBoundingClientRect();
    if (!box) return;
    const below = window.innerHeight - box.bottom;
    setPlace(below >= 280 || below >= box.top
      ? { position: "fixed", top: box.bottom + 4, right: window.innerWidth - box.right }
      : { position: "fixed", bottom: window.innerHeight - box.top + 4, right: window.innerWidth - box.right });
  };
  const setOpenMenu = (next: boolean) => toggle(next);
  const prepareDelete = async () => {
    setError(null);
    let count = artifact.versionCount;
    if (count === undefined) {
      setBusy(true);
      const answer = await getArtifact(client, ref);
      setBusy(false);
      if (!answer.ok) { setError(answer.message); return; }
      count = answer.value.versions.length;
    }
    const message = t("artifacts.actions.deleteConfirm", { title: artifact.title, count });
    if (await confirmDelete(message, { variant: "destructive", initialFocus: "cancel" })) await run("delete");
  };
  const choosePurpose = async (purpose: string) => {
    setBusy(true); setError(null);
    const answer = await setArtifactPurpose(client, ref, purpose === "" ? null : purpose);
    setBusy(false);
    if (answer.ok) setOpenMenu(false);
    else setError(answer.message);
  };
  const run = async (action: "rename" | "star" | "archive" | "copy" | "download" | "delete") => {
    if (busy) return;
    const title = draft?.trim() ?? "";
    if (action === "rename" && (!title || [...title].length > 200 || /\p{Cc}/u.test(title))) { setError(t("artifacts.actions.invalidTitle")); return; }
    setBusy(true); setError(null);
    try {
      if (action === "copy" || action === "download") {
        const answer = await readArtifactText(client, ref, artifact.latestVersion);
        if (!answer.ok) { setError(answer.message); setBusy(false); return; }
        if (action === "copy") { await navigator.clipboard.writeText(answer.value.text); setCopied(true); }
        else { const url = URL.createObjectURL(new Blob([answer.value.text], { type: "text/plain;charset=utf-8" })); const link = document.createElement("a"); link.href = url; link.download = artifactFilename(artifact.kind, artifact.title); link.click(); URL.revokeObjectURL(url); setOpenMenu(false); }
      } else {
        const answer = action === "rename" ? await renameArtifact(client, ref, title)
          : action === "star" ? await setArtifactStarred(client, ref, !artifact.starred)
          : action === "archive" ? await setArtifactArchived(client, ref, artifact.archivedAtMs === undefined)
            : await deleteArtifact(client, ref, artifact.latestVersion, "ui-artifact-" + (globalThis.crypto?.randomUUID?.() ?? String(Date.now()) + Math.random()));
        if (!answer.ok) { setError(answer.message); setBusy(false); return; }
        setDraft(null);
        setOpenMenu(false);
      }
    } catch (cause) { setError(cause instanceof Error ? cause.message : String(cause)); }
    setBusy(false);
  };
  return <div className="artifact-quick-actions" data-artifact-quick-actions="">
    <details ref={details} className="artifact-actions-menu" open={open}
      onToggle={(event) => { if (event.currentTarget.open !== open) toggle(event.currentTarget.open); }}
      onKeyDown={(event) => { if (event.key === "Escape" && open) { event.preventDefault(); event.stopPropagation(); toggle(false); details.current?.querySelector("summary")?.focus(); } }}
      onBlur={(event) => { if (open && !event.currentTarget.contains(event.relatedTarget as Node | null)) toggle(false); }}>
      <summary className="artifact-action artifact-icon-action" aria-label={t("artifacts.actions.more")} data-tooltip={t("artifacts.actions.more")} data-artifact-quick-trigger=""><ArtifactMoreIcon /></summary>
      <div className="artifact-actions-menu-items" role="group" aria-label={t("artifacts.actions.more")} data-artifact-quick-menu={artifact.artifactId} style={place ?? undefined}>
        <button className="artifact-action" type="button" onClick={() => setDraft(artifact.title)}>{t("artifacts.actions.rename")}</button>
        <button className="artifact-action" type="button" disabled={busy} onClick={() => void run("star")}>{t(artifact.starred ? "artifacts.actions.unstar" : "artifacts.actions.star")}</button>
        {canArchive ? <button className="artifact-action" type="button" data-artifact-archive="" disabled={busy} onClick={() => void run("archive")}>{t(artifact.archivedAtMs === undefined ? "artifacts.actions.archive" : "artifacts.actions.unarchive")}</button> : null}
        <button className="artifact-action" type="button" disabled={busy} onClick={() => void run("copy")}>{t(copied ? "artifacts.actions.copied" : "artifacts.actions.copy")}</button>
        <button className="artifact-action" type="button" disabled={busy} onClick={() => void run("download")}>{t("artifacts.actions.download")}</button>
        <button className="artifact-action" type="button" onClick={() => { setOpenMenu(false); openInArtifacts({ artifactId: artifact.artifactId, title: artifact.title, machine }); }}>{t("artifacts.actions.openStudio")}</button>
        {canArchive ? <label className="artifact-menu-purpose"><span>{t("artifacts.library.section.purpose")}</span>
          <select data-artifact-purpose="" disabled={busy} value={artifact.purposeSource === "rule" ? "" : artifact.purpose ?? ""} onChange={(event) => void choosePurpose(event.target.value)}>
            <option value="">{t("artifacts.library.purpose.auto")}</option>
            {ARTIFACT_PURPOSES.map((purpose) => <option key={purpose} value={purpose}>{purposeName(purpose, t)}</option>)}
          </select>
        </label> : null}
        <div className="artifact-menu-separator" role="separator" />
        <button className="artifact-action" type="button" disabled={busy} onClick={() => { setOpenMenu(false); void prepareDelete(); }}>{t("artifacts.actions.delete")}</button>
        {draft !== null ? <form {...imeForm} onSubmit={(event) => { event.preventDefault(); void run("rename"); }}>
          <input autoFocus aria-label={t("artifacts.actions.rename")} value={draft} onChange={(event) => setDraft(event.target.value)} onKeyDown={(event) => { if (event.key === "Escape") setDraft(null); }} />
          <button type="submit" disabled={busy}>{t("artifacts.actions.save")}</button>
          <button type="button" onClick={() => setDraft(null)}>{t("artifacts.actions.cancel")}</button>
        </form> : null}
        {error ? <p role="alert">{error}</p> : null}
      </div>
    </details>
  </div>;
}
