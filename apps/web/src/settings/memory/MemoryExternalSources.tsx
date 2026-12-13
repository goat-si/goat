import { useEffect, useState, type FormEvent } from "react";
import type { MemoryExternalSourceStatus, MemoryExternalSourcesResult } from "@goat2/contracts-rs";
import {
  memoryExternalSourceAdd,
  memoryExternalSourceRefresh,
  memoryExternalSourceRemove,
  memoryExternalSources,
} from "../../host/memory.ts";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import { Button } from "../../providers/ui.tsx";
import { SettingsSkeleton } from "../SettingsPageShell.tsx";
import { formatRelativeMemoryTime } from "./memoryViewModel.ts";
import { useImeSafeFormProps } from "../../ui-state/imeForm.ts";

type Outcome = Awaited<ReturnType<typeof memoryExternalSources>>;
type Client = Parameters<typeof memoryExternalSources>[0];
type Transport = Parameters<typeof memoryExternalSources>[1];

const ERROR_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  external_source_not_absolute: "settings.memory.v3.errorAbsolute",
  external_source_not_found: "settings.memory.v3.errorNotFound",
  external_source_not_directory: "settings.memory.v3.errorDirectory",
  external_source_symlink: "settings.memory.v3.errorSymlink",
  external_source_denied: "settings.memory.v3.errorDenied",
  external_source_home: "settings.memory.v3.errorHome",
  external_source_overlaps_data: "settings.memory.v3.errorOverlap",
  external_source_duplicate: "settings.memory.v3.errorDuplicate",
  external_source_limit: "settings.memory.v3.errorLimit",
  external_source_unknown: "settings.memory.v3.errorUnknown",
  external_source_missing: "settings.memory.v3.errorNotFound",
  external_source_unreadable: "settings.memory.v3.errorUnreadable",
  external_sources_unsupported: "settings.memory.v3.unsupported",
  external_index_error: "settings.memory.v3.errorIndex",
};

function skippedTotal(source: MemoryExternalSourceStatus): number {
  const s = source.skipped;
  return s.tooLarge + s.secret + s.denied + s.symlink + s.unreadable + s.forgotten;
}

export interface MemoryExternalSourcesProps {
  readonly client: Client;
  readonly transport: Transport;
  readonly nowMs?: number | undefined;
}

/** Settings > Memory: external read-only markdown folders (list, add, refresh, remove). */
export function MemoryExternalSources({ client, transport, nowMs }: MemoryExternalSourcesProps) {
  const imeForm = useImeSafeFormProps();
  const t = useWebT();
  const [result, setResult] = useState<MemoryExternalSourcesResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [path, setPath] = useState("");
  const [label, setLabel] = useState("");
  const [removing, setRemoving] = useState<string | null>(null);
  const [retryNonce, setRetryNonce] = useState(0);

  // oxlint-disable-next-line goat/react-effect-budget -- load the source registry for the selected host and discard stale replies
  useEffect(() => {
    let active = true;
    void memoryExternalSources(client, transport)
      .then((outcome) => {
        if (!active) return;
        if (outcome.ok) {
          setResult(outcome.value);
          setError(null);
        } else {
          setError(outcome.reason ?? "unknown");
        }
      })
      .catch(() => {
        if (active) setError("unknown");
      });
    return () => {
      active = false;
    };
  }, [client, transport, retryNonce]);

  const run = async (operation: Promise<Outcome>): Promise<boolean> => {
    setBusy(true);
    setError(null);
    let outcome: Outcome;
    try {
      outcome = await operation;
    } catch {
      setBusy(false);
      setError("unknown");
      return false;
    }
    setBusy(false);
    if (outcome.ok) {
      setResult(outcome.value);
      return true;
    }
    setError(outcome.reason ?? "unknown");
    return false;
  };

  const add = async (event: FormEvent) => {
    event.preventDefault();
    const trimmedLabel = label.trim();
    const ok = await run(
      memoryExternalSourceAdd(
        client,
        { path: path.trim(), ...(trimmedLabel ? { label: trimmedLabel } : {}) },
        transport,
      ),
    );
    if (ok) {
      setPath("");
      setLabel("");
    }
  };

  const now = nowMs ?? Date.now();

  return (
    <section
      id="memory-external-sources"
      className="memory-external-sources"
      data-memory-external-sources=""
      aria-label={t("settings.memory.v3.external")}
    >
      <div className="memory-external-head">
        <h3 className="memory-external-title">{t("settings.memory.v3.external")}</h3>
        <p className="memory-external-hint">{t("settings.memory.v3.empty")}</p>
      </div>
      {error ? (
        <div role="alert" className="memory-external-error" style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10, flexWrap: "wrap" }}>
          <span>{t(ERROR_KEYS[error] ?? "settings.memory.v3.errorGeneric")}</span>
          <Button
            disabled={busy}
            onClick={() => {
              setError(null);
              setRetryNonce((n) => n + 1);
            }}
          >
            {t("settings.memory.retry")}
          </Button>
        </div>
      ) : null}
      {result === null ? (
        error ? null : <SettingsSkeleton compact rows={2} label={t("settings.memory.v3.external")} />
      ) : !result.supported ? (
        <p className="memory-external-hint">{t("settings.memory.v3.unsupported")}</p>
      ) : (
        <>
          {result.sources.map((source) => {
            const skipped = skippedTotal(source);
            return (
              <div className="memory-external-source" key={source.id} data-memory-external-source={source.id}>
                <div className="memory-external-main">
                  <div className="memory-external-name">
                    <strong>{source.label}</strong>
                    <span className="memory-external-state" data-state={source.state}>
                      {t(`settings.memory.v3.state.${source.state}`)}
                    </span>
                  </div>
                  <div className="memory-external-path">{source.path}</div>
                  <div className="memory-external-meta">
                    {t("settings.memory.v3.fileCount", { count: source.fileCount })}
                    {" · "}
                    {t("settings.memory.v3.lastIndexed", {
                      time: formatRelativeMemoryTime(source.lastIndexedAt ?? null, now),
                    })}
                    {skipped > 0 ? ` · ${t("settings.memory.v3.skipped", { count: skipped })}` : ""}
                    {source.skipped.truncated ? ` · ${t("settings.memory.v3.truncated")}` : ""}
                  </div>
                  {source.error ? (
                    <p role="alert" className="memory-external-error">
                      {t(ERROR_KEYS[source.error] ?? "settings.memory.v3.errorGeneric")}
                    </p>
                  ) : null}
                </div>
                <div className="memory-external-actions">
                  <Button
                    disabled={busy}
                    onClick={() => {
                      void run(memoryExternalSourceRefresh(client, { sourceId: source.id }, transport));
                    }}
                  >
                    {t("settings.memory.v3.refresh")}
                  </Button>
                  <Button danger disabled={busy} onClick={() => setRemoving(source.id)}>
                    {t("settings.memory.v3.remove")}
                  </Button>
                </div>
                {removing === source.id ? (
                  <div role="alertdialog" aria-label={t("settings.memory.v3.remove")} className="memory-external-confirm">
                    <p>{t("settings.memory.v3.removeConfirm")}</p>
                    <div className="memory-external-actions">
                      <Button
                        danger
                        disabled={busy}
                        onClick={() => {
                          void run(memoryExternalSourceRemove(client, { sourceId: source.id }, transport)).then((ok) => {
                            if (ok) setRemoving(null);
                          });
                        }}
                      >
                        {t("settings.memory.v3.remove")}
                      </Button>
                      <Button disabled={busy} onClick={() => setRemoving(null)}>
                        {t("settings.memory.tree.cancel")}
                      </Button>
                    </div>
                  </div>
                ) : null}
              </div>
            );
          })}
          <form {...imeForm}
            className="memory-external-form"
            onSubmit={(event) => {
              void add(event);
            }}
          >
            <label className="memory-external-field memory-external-field-path">
              <span>{t("settings.memory.v3.path")}</span>
              <input value={path} onChange={(event) => setPath(event.target.value)} required />
            </label>
            <label className="memory-external-field">
              <span>{t("settings.memory.v3.label")}</span>
              <input value={label} onChange={(event) => setLabel(event.target.value)} />
            </label>
            <button className="memory-external-submit" type="submit" disabled={busy || !path.trim()}>
              {t("settings.memory.v3.add")}
            </button>
          </form>
        </>
      )}
    </section>
  );
}
