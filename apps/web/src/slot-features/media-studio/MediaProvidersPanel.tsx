// Media Studio right-side providers panel: toggle subscription CLIs ON or OFF and
// save or remove BYOK API keys directly into the host secrets vault (never localStorage, never
// echoing stored plaintext). Monochrome neutral controls obeying DESIGN.md.
import { useState } from "react";
import { mediaProviderCliAuth, type MediaProviderStatus } from "@goat2/client";
import { useWebT } from "../../i18n/index.ts";
import { CloseSmallIcon } from "../../media-gen/icons.tsx";
import { sanitizeMediaErrorMessage } from "../../media-gen/studio.ts";
import { deleteMediaProviderKey, saveMediaProviderKey, toggleMediaProvider } from "./mediaProviderActions.ts";
import { MediaProviderMark } from "./MediaStudioOptions.tsx";
import type { MediaStudioController } from "./useMediaStudioController.ts";
import { MediaButton } from "../../media-gen/HintButton.tsx";
import { useImeSafeFormProps } from "../../ui-state/imeForm.ts";

export function MediaProvidersPanel({
  studio,
  onClose,
}: {
  readonly studio: MediaStudioController;
  readonly onClose: () => void;
}) {
  const imeForm = useImeSafeFormProps();
  const t = useWebT();
  const [draftKeys, setDraftKeys] = useState<Record<string, string>>({});
  const [busyProvider, setBusyProvider] = useState<string | null>(null);
  const [errorText, setErrorText] = useState<string | null>(null);

  const localProviders = studio.providers.filter((p) => p.routeKind === "byos_cli");
  const byokProviders = studio.providers.filter((p) => p.routeKind === "byok");

  async function runAction(provider: string, action: () => Promise<void>) {
    setBusyProvider(provider);
    setErrorText(null);
    try {
      await action();
    } catch (err) {
      setErrorText(sanitizeMediaErrorMessage(err instanceof Error ? err.message : null, t("mediaGen.providers.saveFailed"), t));
    }
    setBusyProvider(null);
  }

  const onToggle = (p: MediaProviderStatus) => runAction(p.provider, () => toggleMediaProvider(p.provider, !p.enabled, studio.model));

  function onSaveKey(provider: string) {
    const raw = (draftKeys[provider] ?? "").trim();
    if (!raw) return;
    void runAction(provider, async () => {
      await saveMediaProviderKey(provider, raw);
      setDraftKeys((prev) => ({ ...prev, [provider]: "" }));
    });
  }

  const onDeleteKey = (provider: string) => runAction(provider, () => deleteMediaProviderKey(provider, studio.model));

  function statusLabel(p: MediaProviderStatus): string {
    if (p.routeKind === "byok") {
      if (p.hasStoredKey) return t("mediaGen.providers.keySaved");
      if (p.detected) return t("mediaGen.providers.keyFromEnv");
      return t("mediaGen.providers.keyNotSet");
    }
    switch (mediaProviderCliAuth(p)) {
      case "not_installed":
        return t("mediaGen.providers.notInstalled");
      case "not_signed_in":
        return t("mediaGen.providers.notSignedIn");
      case "signed_in":
        return t("mediaGen.providers.signedIn");
    }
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
                {!isByok ? ` · ${t("mediaGen.providers.routeLocalCli")}` : ""}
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
          <form {...imeForm}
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
              placeholder={p.hasStoredKey ? t("mediaGen.providers.replaceKeyPlaceholder") : t("mediaGen.providers.enterKeyPlaceholder")}
              className="ms-key-input"
              data-media-key-input={p.provider}
              onChange={(e) => setDraftKeys((prev) => ({ ...prev, [p.provider]: e.target.value }))}
            />
            <MediaButton
              type="submit"
              disabled={busy || keyValue.trim().length === 0}
              data-media-key-save={p.provider}
            >
              {t("mediaGen.action.save")}
            </MediaButton>
            {p.hasStoredKey ? (
              <MediaButton
                disabled={busy}
                data-media-key-remove={p.provider}
                onClick={() => void onDeleteKey(p.provider)}
              >
                {t("mediaGen.studio.removeReference")}
              </MediaButton>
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
        <div className="ms-hint" role="alert" data-goat-view-enter="" data-media-providers-error="">
          {errorText}
        </div>
      ) : null}
      {localProviders.length === 0 && byokProviders.length === 0 ? (
        <p className="ms-providers-sub">{t("mediaGen.providers.empty")}</p>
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
