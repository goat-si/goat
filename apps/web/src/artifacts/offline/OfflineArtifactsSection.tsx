// The artifacts this browser saved, on the screen that says every machine is offline (hosted/AllHostsOfflineScreen.tsx).
// Nothing shows when there are none.
import { Suspense, use, useState } from "react";
import "../../i18n/groups/artifactOffline.ts";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { V1BotMarkdown } from "../../surfaces.ts";
import { ArtifactKindIcon } from "../ArtifactIcons.tsx";
import { readCopy, savedCopies, type SavedCopy } from "./offlineCopies.ts";
import { OfflineArtifactReader } from "./OfflineArtifactReader.tsx";
import type { OfflineEntry } from "./offlinePlan.ts";
import "../artifacts.css";

/** Rows shown before the rest is asked for. */
const FIRST_ROWS = 6;

export function OfflineArtifactsSection() {
  const [entries, setEntries] = useState(savedCopies);
  return <Suspense fallback={null}><SavedList saved={entries} readAgain={() => setEntries(savedCopies())} /></Suspense>;
}

function SavedList({ saved, readAgain }: { readonly saved: Promise<readonly OfflineEntry[]>; readonly readAgain: () => void }) {
  const t = useWebT();
  const locale = useWebLocale();
  const entries = use(saved);
  const [all, setAll] = useState(false);
  const [open, setOpen] = useState<SavedCopy | null>(null);
  const [unreadable, setUnreadable] = useState(false);
  if (entries.length === 0) return null;
  const show = async (entry: OfflineEntry) => {
    const copy = await readCopy(entry.key);
    setUnreadable(copy === null);
    setOpen(copy);
    if (!copy) readAgain();
  };
  return (
    <section className="offline-artifacts goat2-onb-well" data-offline-artifacts={entries.length} aria-labelledby="offline-artifacts-title">
      <h2 id="offline-artifacts-title">{t("artifactOffline.section")}</h2>
      <p>{t("artifactOffline.sectionNote")}</p>
      <ul>
        {(all ? entries : entries.slice(0, FIRST_ROWS)).map((entry) => (
          <li key={entry.key}>
            <button type="button" data-offline-artifact={entry.artifactId} onClick={() => void show(entry)}>
              <ArtifactKindIcon kind={entry.kind} />
              <span className="offline-artifact-title">{entry.title}</span>
              <span className="offline-artifact-meta">{t("artifactOffline.row", { machine: entry.machineName, date: new Date(entry.savedAtMs).toLocaleDateString(locale, { dateStyle: "medium" }) })}</span>
            </button>
          </li>
        ))}
      </ul>
      {!all && entries.length > FIRST_ROWS ? <button type="button" className="offline-artifacts-more" onClick={() => setAll(true)}>{t("artifactOffline.more", { count: entries.length - FIRST_ROWS })}</button> : null}
      {unreadable ? <p role="alert">{t("artifactOffline.unreadable")}</p> : null}
      {open ? (
        <div className="offline-artifact-page artifact-viewer" role="dialog" aria-modal="true" aria-label={open.entry.title} onKeyDown={(event) => { if (event.key === "Escape") setOpen(null); }}>
          <div className="artifact-viewer-header"><div className="artifact-viewer-title-row">
            <span className="artifact-viewer-kind"><ArtifactKindIcon kind={open.entry.kind} /></span>
            <h2 className="artifact-viewer-title">{open.entry.title}</h2>
            <span className="artifact-header-spacer" />
            <button type="button" className="artifact-action" data-offline-close="" autoFocus onClick={() => setOpen(null)}>{t("artifactOffline.back")}</button>
          </div></div>
          <OfflineArtifactReader copy={open} renderMarkdown={(text) => <V1BotMarkdown text={text} />} />
        </div>
      ) : null}
    </section>
  );
}
