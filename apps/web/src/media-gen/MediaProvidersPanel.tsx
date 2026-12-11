// Media Studio right-side providers panel: toggle subscription CLIs / OpenCodex ON or OFF and
// save or remove BYOK API keys directly into the host secrets vault (never localStorage, never
// echoing stored plaintext). Monochrome neutral controls obeying DESIGN.md.
import { useState } from "react";
import type { MediaProviderStatus } from "@goat2/client";
import { useWebT } from "../i18n/index.ts";
import { CloseSmallIcon } from "./icons.tsx";
import { MediaProviderMark } from "./MediaStudioOptions.tsx";
import type { MediaStudioController } from "./useMediaStudioController.ts";

export function MediaProvidersPanel({
  studio,
  onClose,
}: {
  readonly studio: MediaStudioController;
  readonly onClose: () => void;
}) {
  const t = useWebT();
  const [draftKeys, setDraftKeys] = useState<Record<string, string>>({});
  const [busyProvider, setBusyProvider] = useState<string | null>(null);
  const [errorText, setErrorText] = useState<string | null>(null);

  const localProviders = studio.providers.filter(
    (p) => p.routeKind === "byos_cli" || p.routeKind === "opencodex",
  );
  const byokProviders = studio.providers.filter((p) => p.routeKind === "byok");

  async function onToggle(p: MediaProviderStatus) {
    setBusyProvider(p.provider);
    setErrorText(null);
    try {
      await studio.toggleProvider(p.provider, !p.enabled);
    } catch (err) {
      setErrorText(err instanceof Error ? err.message : t("mediaGen.providers.saveFailed"));
    }
    setBusyProvider(null);
  }

  async function onSaveKey(provider: string) {
    const raw = (draftKeys[provider] ?? "").trim();
    if (!raw) return;
    setBusyProvider(provider);
    setErrorText(null);
    try {
      await studio.saveProviderKey(provider, raw);
      setDraftKeys((prev) => ({ ...prev, [provider]: "" }));
    } catch (err) {
      setErrorText(err instanceof Error ? err.message : t("mediaGen.providers.saveFailed"));
    }
    setBusyProvider(null);
  }

  async function onDeleteKey(provider: string) {
    setBusyProvider(provider);
    setErrorText(null);
    try {
      await studio.deleteProviderKey(provider);
    } catch (err) {
      setErrorText(err instanceof Error ? err.message : t("mediaGen.providers.saveFailed"));
    }
    setBusyProvider(null);
  }

  function statusLabel(p: MediaProviderStatus): string {
    if (p.routeKind === "byok") {
      if (p.hasStoredKey) return t("mediaGen.providers.keySaved");
      if (p.detected) return t("mediaGen.providers.keyFromEnv");
      return t("mediaGen.providers.keyNotSet");
    }
    if (p.routeKind === "opencodex") {
      return p.detected ? t("mediaGen.providers.running") : t("mediaGen.providers.notDetected");
    }
    return p.detected ? t("mediaGen.providers.signedIn") : t("mediaGen.providers.notSignedIn");
  }

  function renderRow(p: MediaProviderStatus) {
    const busy = busyProvider === p.provider;
    const keyValue = draftKeys[p.provider] ?? "";
    const isByok = p.routeKind === "byok";
    return (
      <div key={p.provider} className="ms-prov-card" data-media-provider-row={p.provider}>
        <div className="ms-prov-head">
          <div className="ms-prov-id">
            <MediaProviderMark provider={p.provider} size={14} />
            <div className="ms-prov-text">
              <span className="ms-prov-name">{p.displayName}</span>
              <span className="ms-prov-status">
                {statusLabel(p)}
                {p.routeDetail && !isByok ? ` · ${p.routeDetail}` : ""}
              </span>
            </div>
          </div>
          <button
            type="button"
            role="switch"
            aria-checked={p.enabled}
            aria-label={t("mediaGen.providers.toggleAria", { name: p.displayName })}
            disabled={busy}
            className="ms-switch"
            data-media-provider-toggle={p.provider}
            onClick={() => void onToggle(p)}
          >
            <span className="ms-switch-thumb" />
          </button>
        </div>
        {isByok ? (
          <form
            className="ms-key-row"
            onSubmit={(e) => {
              e.preventDefault();
              void onSaveKey(p.provider);
            }}
          >
            <input
              type="password"
              autoComplete="off"
              spellCheck={false}
              value={keyValue}
              disabled={busy}
              aria-label={t("mediaGen.providers.keyInputAria", { name: p.displayName })}
              placeholder={p.hasStoredKey ? t("mediaGen.providers.replaceKeyPlaceholder") : (p.secretName ?? t("mediaGen.route.byok"))}
              className="ms-key-input"
              data-media-key-input={p.provider}
              onChange={(e) => setDraftKeys((prev) => ({ ...prev, [p.provider]: e.target.value }))}
            />
            <button
              type="submit"
              className="ms-pill"
              disabled={busy || keyValue.trim().length === 0}
              data-media-key-save={p.provider}
            >
              {t("mediaGen.action.save")}
            </button>
            {p.hasStoredKey ? (
              <button
                type="button"
                className="ms-pill"
                disabled={busy}
                data-media-key-remove={p.provider}
                onClick={() => void onDeleteKey(p.provider)}
              >
                {t("mediaGen.studio.removeReference")}
              </button>
            ) : null}
          </form>
        ) : null}
      </div>
    );
  }

  return (
    <aside className="ms-providers-pane" aria-label={t("mediaGen.providers.title")} data-media-providers-panel="">
      <div className="ms-providers-head">
        <span className="ms-providers-title">{t("mediaGen.providers.title")}</span>
        <button
          type="button"
          className="ms-icon-btn"
          aria-label={t("mediaGen.lightbox.close")}
          onClick={onClose}
          data-media-providers-close=""
        >
          <CloseSmallIcon className="size-3.5" />
        </button>
      </div>
      <p className="ms-providers-sub">{t("mediaGen.providers.subtitle")}</p>
      {errorText ? (
        <div className="ms-hint" role="alert" data-media-providers-error="">
          {errorText}
        </div>
      ) : null}
      {localProviders.length > 0 ? (
        <div className="ms-providers-group">
          <div className="ms-group-label">{t("mediaGen.providers.groupLocal")}</div>
          {localProviders.map(renderRow)}
        </div>
      ) : null}
      {byokProviders.length > 0 ? (
        <div className="ms-providers-group">
          <div className="ms-group-label">{t("mediaGen.providers.groupApiKeys")}</div>
          {byokProviders.map(renderRow)}
        </div>
      ) : null}
    </aside>
  );
}
