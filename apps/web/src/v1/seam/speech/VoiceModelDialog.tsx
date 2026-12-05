// Seam: GOAT 2 counterpart of GOAT 1 apps/web/src/speech/VoiceModelDialog.tsx @ 916b5ccc1b2. Same shape (search,
// "Downloaded only", one row per catalog model with its size and Download / Select / Remove), reading the host's
// /api/speech/catalog. The consent is the download itself: the description says what is downloaded, from where and that
// recordings stay on the machine, and nothing downloads without the Download click (VoiceModelDialog.tsx:261-273).
// GOAT 1 shows only "Updating voice model…" while it works (line 157); this shows the download's progress and size.
import { useEffect, useRef, useState } from "react";
import { useWebT } from "../../../i18n/index.ts";
import { Button } from "../../components/ui/button";
import {
  Dialog,
  DialogDescription,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../../components/ui/dialog";
import {
  changeSpeechModel,
  fetchSpeechCatalog,
  formatMegabytes,
  formatModelSize,
  sortSpeechModels,
  type SpeechCatalog,
  type SpeechModelAction,
} from "../../../voice/speechModels.ts";

const POLL_MS = 1_000;

export interface VoiceModelDialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  /** The host transcribes on this device (loopback); otherwise on the machine the app is connected to. */
  readonly local: boolean;
  /** A model was downloaded, selected or removed: the caller re-reads the speech status. */
  readonly onModelsChanged: () => void;
}

export function VoiceModelDialog({ open, onOpenChange, local, onModelsChanged }: VoiceModelDialogProps) {
  const t = useWebT();
  const [catalog, setCatalog] = useState<SpeechCatalog | null>(null);
  const [search, setSearch] = useState("");
  const [installedOnly, setInstalledOnly] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const generation = useRef(0);
  const wasActive = useRef(false);
  const changed = useRef(onModelsChanged);
  changed.current = onModelsChanged;
  const download = catalog?.download ?? null;
  const active = download !== null && download.state !== "failed";

  const load = async (current: number) => {
    const next = await fetchSpeechCatalog(t("voice.models.loadFailed"));
    if (generation.current !== current) return;
    const isActive = next.download !== null && next.download.state !== "failed";
    // A download that just finished (or was cancelled) changes what the microphone can do.
    if (wasActive.current && !isActive) changed.current();
    wasActive.current = isActive;
    setCatalog(next);
  };

  // ratchet-allow react-effect-hooks -- Load the host catalog when the dialog opens and poll it while a download runs.
  useEffect(() => {
    if (!open) return;
    const current = ++generation.current;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const poll = () => {
      load(current)
        .then(() => setError(null))
        .catch((cause: unknown) => {
          if (generation.current === current) setError(cause instanceof Error ? cause.message : t("voice.models.loadFailed"));
        })
        .finally(() => {
          if (generation.current === current && active) timer = setTimeout(poll, POLL_MS);
        });
    };
    poll();
    return () => {
      generation.current++;
      if (timer !== null) clearTimeout(timer);
    };
  }, [open, active]);

  const mutate = async (action: SpeechModelAction, modelId: string) => {
    if (busy) return;
    const current = generation.current;
    setBusy(true);
    setError(null);
    try {
      await changeSpeechModel(action, modelId, t("voice.models.updateFailed"));
      await load(current);
      if (action !== "download") changed.current();
    } catch (cause) {
      if (generation.current === current) setError(cause instanceof Error ? cause.message : t("voice.models.updateFailed"));
    } finally {
      if (generation.current === current) setBusy(false);
    }
  };

  const models = sortSpeechModels(catalog?.models ?? [], search, installedOnly);
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogPopup data-voice-model-dialog="">
        <DialogHeader>
          <DialogTitle>{t("voice.models.title")}</DialogTitle>
          <DialogDescription>{local ? t("voice.models.consentLocal") : t("voice.models.consentRemote")}</DialogDescription>
        </DialogHeader>
        <DialogPanel className="flex flex-col gap-2">
          {error ? <p role="alert" className="text-sm text-error-foreground">{error}</p> : null}
          {busy ? <p role="status" className="text-sm text-muted-foreground">{t("voice.models.updating")}</p> : null}
          <div className="flex flex-wrap items-center gap-3 text-sm">
            <label className="flex items-center gap-2">
              {t("voice.models.search")}
              <input className="rounded border px-2 py-1" value={search} onChange={(event) => setSearch(event.target.value)} />
            </label>
            <label className="flex items-center gap-2">
              <input type="checkbox" checked={installedOnly} onChange={(event) => setInstalledOnly(event.target.checked)} />
              {t("voice.models.downloadedOnly")}
            </label>
          </div>
          {models.map((model) => {
            const mine = download?.modelId === model.id ? download : null;
            const percent = mine && mine.totalBytes > 0 ? Math.min(100, Math.floor((mine.downloadedBytes / mine.totalBytes) * 100)) : 0;
            return (
              <div key={model.id} data-voice-model={model.id} className="flex items-center justify-between gap-3 border-t py-2">
                <div className="min-w-0">
                  <p className="text-sm text-foreground">
                    {model.name}
                    {model.selected ? " " + t("voice.models.selected") : ""}
                    {model.recommended ? <span className="ml-2 rounded-full bg-accent px-1.5 text-xs text-muted-foreground">{t("voice.models.recommended")}</span> : null}
                  </p>
                  <p className="text-xs text-muted-foreground">
                    {model.description} · {t("voice.models.size", { size: formatModelSize(model.size) })}
                  </p>
                  {mine?.state === "downloading" ? (
                    <div className="mt-1 flex items-center gap-2">
                      <progress className="h-1.5 w-40" max={100} value={percent} aria-label={t("voice.models.progressLabel", { name: model.name })} />
                      <span role="status" className="text-xs tabular-nums text-muted-foreground">
                        {t("voice.models.downloading", { percent, done: formatMegabytes(mine.downloadedBytes), total: formatMegabytes(mine.totalBytes) })}
                      </span>
                    </div>
                  ) : mine?.state === "verifying" ? (
                    <p role="status" className="mt-1 text-xs text-muted-foreground">{t("voice.models.verifying")}</p>
                  ) : mine?.state === "failed" ? (
                    <p role="alert" className="mt-1 text-xs text-error-foreground">{t("voice.models.failed", { error: mine.error ?? "" })}</p>
                  ) : null}
                </div>
                <div className="flex shrink-0 gap-1">
                  {mine && mine.state !== "failed" ? (
                    <Button size="sm" variant="outline" disabled={busy} onClick={() => void mutate("cancel", model.id)}>
                      {t("voice.models.cancelDownload")}
                    </Button>
                  ) : !model.installed ? (
                    <Button size="sm" variant="outline" disabled={busy || active} onClick={() => void mutate("download", model.id)}>
                      {t("voice.models.download")}
                    </Button>
                  ) : (
                    <>
                      <Button size="sm" variant="outline" disabled={busy || model.selected} onClick={() => void mutate("select", model.id)}>
                        {t("voice.models.select")}
                      </Button>
                      <Button size="sm" variant="outline" disabled={busy} onClick={() => void mutate("remove", model.id)}>
                        {t("voice.models.remove")}
                      </Button>
                    </>
                  )}
                </div>
              </div>
            );
          })}
        </DialogPanel>
      </DialogPopup>
    </Dialog>
  );
}
