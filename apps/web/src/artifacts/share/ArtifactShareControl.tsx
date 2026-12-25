// Sharing one artifact version by link (docs/design/artifacts-publish.md): the header's Share button, which says when the
// artifact is shared, and its dialog. The person sees what is taken out of the copy before a link exists, copies a link
// again at any time, and ends it. Shown only in a window on the artifact's own machine (host_status.artifactShares).
import { useState, useSyncExternalStore } from "react";
import { Button } from "../../components/ui/button.tsx";
import { Dialog, DialogDescription, DialogFooter, DialogHeader, DialogPanel, DialogPopup, DialogTitle } from "../../components/ui/dialog.tsx";
import type { HostClient } from "../../host/client.ts";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { ArtifactShareIcon } from "../ArtifactIcons.tsx";
import "../../i18n/groups/artifactShare.ts";
import type { ArtifactRef } from "../api.ts";
import { diffLines } from "../lineDiff.ts";
import { ArtifactShareStore } from "./shareStore.ts";
import "../artifacts.css";

const DAY_MS = 24 * 60 * 60 * 1000;
const LIVES = [
  { days: 1, label: "artifactShare.life.day" },
  { days: 7, label: "artifactShare.life.week" },
  { days: 30, label: "artifactShare.life.month" },
  { days: 90, label: "artifactShare.life.quarter" },
] as const;

const PROBLEMS = {
  redaction_review_required: "artifactShare.problem.changed",
  share_address_in_use: "artifactShare.problem.address",
  share_limit: "artifactShare.problem.limit",
} as const;

const REACH = { this_machine: "artifactShare.local", network: "artifactShare.network", public: "artifactShare.public" } as const;

async function writeClipboard(text: string): Promise<boolean> {
  try { await navigator.clipboard.writeText(text); return true; } catch { return false; }
}

export interface ArtifactShareControlProps {
  readonly client: HostClient;
  readonly artifact: ArtifactRef;
  readonly title: string;
  /** The version on screen: the one a new link opens. */
  readonly version: number;
}

export function ArtifactShareControl(props: ArtifactShareControlProps) {
  const t = useWebT();
  const [store] = useState(() => new ArtifactShareStore(props.client, props.artifact));
  const { shares } = useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
  const [open, setOpen] = useState(false);
  const count = shares?.shares.length ?? 0;
  const label = count > 0 ? t("artifactShare.shared", { count }) : t("artifactShare.action");
  const show = () => { void store.review(props.version); setOpen(true); };
  return (
    <>
      <button type="button" className={"artifact-action artifact-icon-action artifact-share" + (count > 0 ? " artifact-share-on" : "")} data-artifact-share={count} aria-haspopup="dialog" aria-label={label} data-tooltip={label} onClick={show}>
        <ArtifactShareIcon />
        {count > 0 ? <span className="artifact-share-count" aria-hidden="true">{count}</span> : null}
      </button>
      {open ? <ShareDialog store={store} title={props.title} onClose={() => setOpen(false)} /> : null}
    </>
  );
}

function ShareDialog(props: { readonly store: ArtifactShareStore; readonly title: string; readonly onClose: () => void }) {
  const t = useWebT();
  const locale = useWebLocale();
  const { store } = props;
  const { version, shares, review, busy, problem: refused } = useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
  const [days, setDays] = useState(7);
  const [ended, setEnded] = useState(false);
  const [copied, setCopied] = useState<string | null>(null);
  const [copyFailed, setCopyFailed] = useState(false);
  const known = refused?.reason && refused.reason in PROBLEMS ? PROBLEMS[refused.reason as keyof typeof PROBLEMS] : null;
  const problem = known ? t(known) : refused ? refused.message || t("artifactShare.failed") : copyFailed ? t("artifactShare.problem.copy") : null;

  const copy = async (id: string, url: string) => {
    const done = await writeClipboard(url);
    setCopied(done ? id : null);
    setCopyFailed(!done);
  };
  const create = async () => {
    setEnded(false);
    const made = await store.create(days * DAY_MS);
    if (made) await copy(made.snapshotId, made.url);
  };
  const end = async (snapshotId: string) => { setEnded(await store.end(snapshotId)); };

  const links = shares?.shares ?? [];
  const blocked = review?.value.blocked;
  const changes = review?.value.sharedText !== undefined ? diffLines(review.source, review.value.sharedText).lines.filter((line) => line.kind !== "same") : [];
  const found = review?.value.findings.length ?? 0;
  const renamed = review && review.value.sharedTitle !== props.title;
  const date = (ms: number) => new Date(ms).toLocaleString(locale, { dateStyle: "medium", timeStyle: "short" });
  return (
    <Dialog open onOpenChange={(open) => { if (!open) props.onClose(); }}>
      <DialogPopup data-artifact-share-dialog="" className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{t("artifactShare.title", { title: props.title })}</DialogTitle>
          <DialogDescription>{t("artifactShare.description", { version: version ?? 0 })}</DialogDescription>
        </DialogHeader>
        <DialogPanel>
          <div className="artifact-share-body">
            {shares ? <p className="artifact-share-note" data-artifact-share-address={shares.reach}>{t(REACH[shares.reach as keyof typeof REACH] ?? "artifactShare.network")}</p> : null}
            {shares && links.length > 0 && !shares.listening ? <p role="alert" data-artifact-share-closed="">{t("artifactShare.notListening")}</p> : null}
            {review === null && problem === null ? <p className="artifact-share-note" role="status">{t("artifactShare.checking")}</p> : null}
            {blocked ? <p data-artifact-share-blocked="">{t("artifactShare.blocked")}</p> : null}
            {review && !blocked ? (
              <section data-artifact-share-review={found}>
                <p>{found > 0 || renamed ? t("artifactShare.found") : t("artifactShare.clean")}</p>
                {renamed ? <p className="artifact-share-note">{t("artifactShare.renamed", { title: review.value.sharedTitle })}</p> : null}
                {changes.length > 0 ? (
                  <div className="artifact-share-changes" tabIndex={0} role="region" aria-label={t("artifactShare.changes")}>
                    <table className="artifact-diff"><tbody>
                      {changes.map((line, index) => (
                        <tr key={index} data-diff={line.kind}>
                          <td className="artifact-diff-num">{line.kind === "removed" ? line.oldLine : line.newLine}</td>
                          <td className="artifact-diff-sign">{line.kind === "added" ? "+" : "-"}</td>
                          <td className="artifact-diff-text">{line.text}</td>
                        </tr>
                      ))}
                    </tbody></table>
                  </div>
                ) : null}
                <div className="artifact-share-life">
                  <span id="artifact-share-life">{t("artifactShare.life")}</span>
                  <div className="artifact-segmented goat2-segmented" role="radiogroup" aria-labelledby="artifact-share-life">
                    {LIVES.map((life) => <button key={life.days} type="button" role="radio" aria-checked={days === life.days} className="artifact-segment goat2-segment" data-artifact-share-life={life.days} onClick={() => setDays(life.days)}>{t(life.label)}</button>)}
                  </div>
                </div>
              </section>
            ) : null}
            {links.length > 0 ? (
              <section>
                <h3 className="artifact-share-heading">{t("artifactShare.links")}</h3>
                <ul className="artifact-share-links">
                  {links.map((link) => (
                    <li key={link.snapshotId} data-artifact-share-link={link.snapshotId}>
                      <span>{t("artifactShare.link", { version: link.version, date: date(link.expiresAtMs) })}</span>
                      <Button type="button" size="sm" variant="outline" data-artifact-share-copy="" onClick={() => void copy(link.snapshotId, link.url)}>{t(copied === link.snapshotId ? "artifactShare.copied" : "artifactShare.copy")}</Button>
                      <Button type="button" size="sm" variant="ghost" data-artifact-share-end="" disabled={busy} onClick={() => void end(link.snapshotId)}>{t("artifactShare.end")}</Button>
                    </li>
                  ))}
                </ul>
              </section>
            ) : null}
            {ended ? <p className="artifact-share-note" role="status">{t("artifactShare.ended")}</p> : null}
            {problem ? <p role="alert" data-artifact-share-problem="">{problem}</p> : null}
          </div>
        </DialogPanel>
        <DialogFooter>
          <Button type="button" data-slot="dialog-action" data-artifact-share-create="" disabled={busy || review === null || Boolean(blocked)} onClick={() => void create()}>{t("artifactShare.create")}</Button>
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}
