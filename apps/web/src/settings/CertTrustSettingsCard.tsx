// Settings › Security & System › Local HTTPS Certificate Trust (PRD Part 6: certTrust).
// Zero useEffect: backed by a lightweight external store over window.goat2Desktop.preview.certTrust.
import { useSyncExternalStore } from "react";
import { useWebT } from "../i18n/index.ts";
import { Button, MUTED, text } from "../providers/ui.tsx";
import { SETTINGS_SINGLE_COLUMN_MAX_WIDTH } from "./SettingsPageShell.tsx";
import { CARD_STYLE } from "./projects/styles.tsx";

export interface TrustedCertificateItem {
  readonly partition: string;
  readonly origin: string;
  readonly fingerprint: string;
  readonly error: string;
}

interface CertTrustStoreState {
  readonly loaded: boolean;
  readonly loading: boolean;
  readonly busyKey: string | null;
  readonly items: ReadonlyArray<TrustedCertificateItem>;
  readonly error: string | null;
}

let state: CertTrustStoreState = {
  loaded: false,
  loading: false,
  busyKey: null,
  items: [],
  error: null,
};
const listeners = new Set<() => void>();

function emit(next: CertTrustStoreState) {
  state = next;
  for (const fn of listeners) fn();
}

function readCertTrustBridge() {
  return typeof window !== "undefined" ? window.goat2Desktop?.preview?.certTrust : undefined;
}

async function refreshCertTrustApprovals(): Promise<void> {
  const bridge = readCertTrustBridge();
  if (!bridge) {
    emit({ loaded: true, loading: false, busyKey: null, items: [], error: null });
    return;
  }
  if (state.loading) return;
  emit({ ...state, loading: true, error: null });
  try {
    const list = await bridge.list();
    emit({ loaded: true, loading: false, busyKey: null, items: [...list], error: null });
  } catch (err) {
    emit({
      loaded: true,
      loading: false,
      busyKey: null,
      items: state.items,
      error: err instanceof Error ? err.message : String(err),
    });
  }
}

async function revokeSingle(item: TrustedCertificateItem): Promise<void> {
  const bridge = readCertTrustBridge();
  if (!bridge) return;
  const key = `${item.partition}|${item.origin}|${item.fingerprint}`;
  emit({ ...state, busyKey: key, error: null });
  try {
    await bridge.revoke({ partition: item.partition, origin: item.origin, fingerprint: item.fingerprint });
    const list = await bridge.list();
    emit({ loaded: true, loading: false, busyKey: null, items: [...list], error: null });
  } catch (err) {
    emit({
      ...state,
      busyKey: null,
      error: err instanceof Error ? err.message : String(err),
    });
  }
}

async function revokeAll(): Promise<void> {
  const bridge = readCertTrustBridge();
  if (!bridge) return;
  emit({ ...state, busyKey: "__all__", error: null });
  try {
    await bridge.revokeAll();
    const list = await bridge.list();
    emit({ loaded: true, loading: false, busyKey: null, items: [...list], error: null });
  } catch (err) {
    emit({
      ...state,
      busyKey: null,
      error: err instanceof Error ? err.message : String(err),
    });
  }
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  if (!state.loaded && !state.loading && readCertTrustBridge()) {
    void refreshCertTrustApprovals();
  }
  return () => {
    listeners.delete(listener);
  };
}

function snapshot(): CertTrustStoreState {
  return state;
}

export function CertTrustSettingsCard() {
  const t = useWebT();
  const bridge = readCertTrustBridge();
  const snap = useSyncExternalStore(subscribe, snapshot, snapshot);
  if (!bridge) return null;

  return (
    <div
      id="certificates"
      data-cert-trust-settings=""
      style={{
        boxSizing: "border-box",
        marginInline: "auto",
        maxWidth: SETTINGS_SINGLE_COLUMN_MAX_WIDTH,
        padding: "0 28px 36px",
        width: "100%",
      }}
    >
      <div style={{ ...CARD_STYLE, display: "flex", flexDirection: "column", gap: 12 }}>
        <div style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 12 }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 3 }}>
            <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600, color: "var(--fg-primary)" }}>
              {t("settings.certTrust.title")}
            </h3>
            <p style={{ margin: 0, ...text(13, MUTED) }}>
              {t("settings.certTrust.description")}
            </p>
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
            <Button
              disabled={snap.loading || snap.busyKey !== null}
              onClick={() => void refreshCertTrustApprovals()}
            >
              {t("settings.certTrust.refresh")}
            </Button>
            {snap.items.length > 0 ? (
              <Button
                disabled={snap.busyKey !== null}
                onClick={() => void revokeAll()}
              >
                {t("settings.certTrust.revokeAll")}
              </Button>
            ) : null}
          </div>
        </div>

        {snap.error ? (
          <div role="alert" style={{ fontSize: 12, color: "var(--signal-danger-text, var(--signal-danger))" }}>
            {snap.error}
          </div>
        ) : null}

        {snap.loading && !snap.loaded ? (
          <div style={text(13, MUTED)}>{t("settings.certTrust.loading")}</div>
        ) : snap.items.length === 0 ? (
          <div data-cert-trust-empty="" style={text(13, MUTED)}>
            {t("settings.certTrust.empty")}
          </div>
        ) : (
          <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            {snap.items.map((item) => {
              const key = `${item.partition}|${item.origin}|${item.fingerprint}`;
              const busy = snap.busyKey === key || snap.busyKey === "__all__";
              return (
                <div
                  key={key}
                  data-cert-trust-row={item.origin}
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 12,
                    padding: "8px 10px",
                    borderRadius: 8,
                    border: "1px solid var(--border-subtle)",
                    backgroundColor: "var(--surface-code-well)",
                  }}
                >
                  <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
                    <span style={{ fontSize: 13, fontWeight: 500, color: "var(--fg-primary)", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                      {item.origin}
                    </span>
                    <span style={{ fontSize: 12, fontFamily: "var(--font-mono)", color: "var(--fg-muted)", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                      {item.fingerprint}
                    </span>
                  </div>
                  <Button disabled={busy} onClick={() => void revokeSingle(item)}>
                    {t("settings.certTrust.revoke")}
                  </Button>
                </div>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
}
