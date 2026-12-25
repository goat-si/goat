// Seam: GOAT 2 counterpart of GOAT 1 apps/web/src/speech/VoiceModelDialog.tsx @ 916b5ccc1b2. Same shape (search,
// "Downloaded only", one row per catalog model with its size and Download / Select / Remove), reading the host's
// /api/speech/catalog. The consent is the download itself: the description says what is downloaded, from where and that
// recordings stay on the machine, and nothing downloads without the Download click (VoiceModelDialog.tsx:261-273).
// GOAT 1 shows only "Updating voice model…" while it works (line 157); this shows the download's progress and size.
import "../i18n/groups/voiceModels.ts";
import { useEffect, useRef, useState, type RefObject } from "react";
import { visibleTimeout } from "../lib/visibleInterval.ts";
import { useLatestRef } from "../lib/useLatest.ts";
import { useWebT } from "../i18n/index.ts";
import { Button } from "../components/ui/button";
import { Checkbox } from "../components/ui/checkbox";
import {
  Dialog,
  DialogClose,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../components/ui/dialog";
import { Input } from "../components/ui/input";
import {
  changeSpeechModel,
  fetchSpeechCatalog,
  formatMegabytes,
  formatModelSize,
  sortSpeechModels,
  type SpeechCatalog,
  type SpeechModelAction,
} from "../voice/speechModels.ts";

const POLL_MS = 1_000;

export interface VoiceModelDialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  /** The host transcribes on this device (loopback); otherwise on the machine the app is connected to. */
  readonly local: boolean;
  /** A model was downloaded, selected or removed: the caller re-reads the speech status. */
  readonly onModelsChanged: () => void;
}

// Outside the component: React Compiler does not compile try/finally.
async function mutateSpeechModel(
  { busy, session, setBusy, setError, load, changed, t }: {
    readonly busy: boolean;
    readonly session: RefObject<number>;
    readonly setBusy: (busy: boolean) => void;
    readonly setError: (error: string | null) => void;
    readonly load: (current: number) => Promise<void>;
    readonly changed: RefObject<() => void>;
    readonly t: ReturnType<typeof useWebT>;
  },
  action: SpeechModelAction,
  modelId: string,
) {
  if (busy) return;
  const current = session.current;
  setBusy(true);
  setError(null);
  try {
    await changeSpeechModel(action, modelId, t("voiceModels.updateFailed"));
    await load(current);
    if (action !== "download") changed.current();
  } catch (cause) {
    if (session.current === current) setError(cause instanceof Error ? cause.message : t("voiceModels.updateFailed"));
  } finally {
    if (session.current === current) setBusy(false);
  }
}

export function VoiceModelDialog({ open, onOpenChange, local, onModelsChanged }: VoiceModelDialogProps) {
  const t = useWebT();
  const [catalog, setCatalog] = useState<SpeechCatalog | null>(null);
  const [search, setSearch] = useState("");
  const [installedOnly, setInstalledOnly] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // One session per opening; polls and mutations of a closed dialog are dropped.
  const session = useRef(0);
  // Catalog answers apply in request order, so a slow poll cannot undo a newer mutation's answer.
  const requested = useRef(0);
  const applied = useRef(0);
  const wasActive = useRef(false);
  const changed = useLatestRef(onModelsChanged);
  const download = catalog?.download ?? null;
  const active = download !== null && download.state !== "failed";

  const load = async (current: number) => {
    const order = ++requested.current;
    const next = await fetchSpeechCatalog(t("voiceModels.loadFailed"));
    if (session.current !== current || order < applied.current) return;
    applied.current = order;
    const isActive = next.download !== null && next.download.state !== "failed";
    // A download that just finished (or was cancelled) changes what the microphone can do.
    if (wasActive.current && !isActive) changed.current();
    wasActive.current = isActive;
    setCatalog(next);
  };

  // ratchet-allow react-effect-hooks -- Load the host catalog when the dialog opens; closing drops late answers.
  useEffect(() => {
    if (!open) return;
    const current = ++session.current;
    load(current).catch((cause: unknown) => {
      if (session.current === current) setError(cause instanceof Error ? cause.message : t("voiceModels.loadFailed"));
    });
    return () => {
      session.current++;
    };
  }, [open]);

  // ratchet-allow react-effect-hooks -- Poll the host catalog every second while a download runs.
  useEffect(() => {
    if (!open || !active) return;
    const current = session.current;
    let stopped = false;
    let cancelPoll: () => void = () => undefined;
    const poll = () => {
      load(current)
        .then(() => {
          if (!stopped) setError(null);
        })
        .catch((cause: unknown) => {
          if (!stopped && session.current === current) setError(cause instanceof Error ? cause.message : t("voiceModels.loadFailed"));
        })
        .finally(() => {
          if (!stopped && session.current === current) cancelPoll = visibleTimeout(poll, POLL_MS);
        });
    };
    cancelPoll = visibleTimeout(poll, POLL_MS);
    return () => {
      stopped = true;
      cancelPoll();
    };
  }, [open, active]);

  const mutate = (action: SpeechModelAction, modelId: string) =>
    mutateSpeechModel({ busy, session, setBusy, setError, load, changed, t }, action, modelId);

  const models = sortSpeechModels(catalog?.models ?? [], search, installedOnly);
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogPopup data-voice-model-dialog="">
        <DialogHeader>
          <DialogTitle>{t("voiceModels.title")}</DialogTitle>
          <DialogDescription>{local ? t("voiceModels.consentLocal") : t("voiceModels.consentRemote")}</DialogDescription>
        </DialogHeader>
        <DialogPanel className="flex flex-col gap-3">
          {error ? <p role="alert" className="text-xs text-[var(--goat2-danger-text)]">{error}</p> : null}
          {busy ? <p role="status" className="text-xs text-muted-foreground">{t("voiceModels.updating")}</p> : null}
          <div className="flex flex-wrap items-center gap-3 text-sm">
            <label className="flex flex-1 min-w-44 items-center gap-2 text-xs font-medium text-muted-foreground">
              <span className="shrink-0">{t("voiceModels.search")}</span>
              <Input size="sm" value={search} onChange={(event) => setSearch(event.target.value)} />
            </label>
            <label className="inline-flex cursor-pointer items-center gap-2 text-xs font-medium text-foreground">
              <Checkbox checked={installedOnly} onCheckedChange={(checked) => setInstalledOnly(checked === true)} />
              <span>{t("voiceModels.downloadedOnly")}</span>
            </label>
          </div>
          {models.map((model) => {
            const mine = download?.modelId === model.id ? download : null;
            const percent = mine && mine.totalBytes > 0 ? Math.min(100, Math.floor((mine.downloadedBytes / mine.totalBytes) * 100)) : 0;
            return (
              <div key={model.id} data-voice-model={model.id} className="flex items-center justify-between gap-3 border-t border-[var(--goat2-overlay-divider)] py-2.5">
                <div className="min-w-0">
                  <p className="text-sm font-medium text-foreground">
                    {model.name}
                    {model.selected ? " " + t("voiceModels.selected") : ""}
                    {model.recommended ? <span className="ml-2 rounded-full border border-[var(--goat2-overlay-divider)] bg-[var(--surface-code-well)] px-1.5 py-0.5 text-xs font-normal text-muted-foreground">{t("voiceModels.recommended")}</span> : null}
                  </p>
                  <p className="text-xs text-muted-foreground">
                    {model.description} · {t("voiceModels.size", { size: formatModelSize(model.size) })}
                  </p>
                  {mine?.state === "downloading" ? (
                    <div className="mt-1.5 flex items-center gap-2">
                      <div
                        role="progressbar"
                        aria-valuemin={0}
                        aria-valuemax={100}
                        aria-valuenow={percent}
                        aria-label={t("voiceModels.progressLabel", { name: model.name })}
                        className="h-1.5 w-40 overflow-hidden rounded-full bg-[var(--surface-code-well)]"
                      >
                        <div
                          className="h-full rounded-full bg-foreground transition-[width] duration-150 ease-out motion-reduce:transition-none"
                          style={{ width: `${percent}%` }}
                        />
                      </div>
                      <span role="status" className="text-xs tabular-nums text-muted-foreground">
                        {t("voiceModels.downloading", { percent, done: formatMegabytes(mine.downloadedBytes), total: formatMegabytes(mine.totalBytes) })}
                      </span>
                    </div>
                  ) : mine?.state === "verifying" ? (
                    <p role="status" className="mt-1 text-xs text-muted-foreground">{t("voiceModels.verifying")}</p>
                  ) : mine?.state === "failed" ? (
                    <p role="alert" className="mt-1 text-xs text-[var(--goat2-danger-text)]">{t("voiceModels.failed", { error: mine.error ?? "" })}</p>
                  ) : null}
                </div>
                <div className="flex shrink-0 gap-1">
                  {mine && mine.state !== "failed" ? (
                    <Button size="sm" variant="outline" disabled={busy} onClick={() => void mutate("cancel", model.id)}>
                      {t("voiceModels.cancelDownload")}
                    </Button>
                  ) : !model.installed ? (
                    <Button size="sm" variant="outline" disabled={busy || active} onClick={() => void mutate("download", model.id)}>
                      {t("voiceModels.download")}
                    </Button>
                  ) : (
                    <>
                      <Button size="sm" variant="outline" disabled={busy || model.selected} onClick={() => void mutate("select", model.id)}>
                        {t("voiceModels.select")}
                      </Button>
                      <Button size="sm" variant="outline" disabled={busy} onClick={() => void mutate("remove", model.id)}>
                        {t("voiceModels.remove")}
                      </Button>
                    </>
                  )}
                </div>
              </div>
            );
          })}
        </DialogPanel>
        <DialogFooter>
          <DialogClose render={<Button type="button" size="sm" variant="outline" />}>
            {t("devImport.done")}
          </DialogClose>
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}
