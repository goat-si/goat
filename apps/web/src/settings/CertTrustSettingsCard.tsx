// Settings › Security & System › Local HTTPS Certificate Trust (PRD Part 6: certTrust).
// Zero useEffect: backed by a lightweight external store over window.goat2Desktop.preview.certTrust.
import { useId, useRef, useState, useSyncExternalStore, type CSSProperties } from "react";
import { useEscapeLayer } from "../cua/useEscapeLayer.ts";
import { useWebT, webT } from "../i18n/index.ts";
import { Button, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import { ESCAPE_OWNER_SELECTOR, isNonBlockingOverlay } from "../ui-state/escapeStack.ts";
import { SETTINGS_SINGLE_COLUMN_MAX_WIDTH } from "./SettingsPageShell.tsx";
import { CARD_STYLE, SECONDARY_BUTTON, SUBTLE_BOX_STYLE, disabledStyle } from "./projects/styles.tsx";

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

/** The busy and confirming key of "Revoke all"; a row uses its certKey. */
const ALL_KEY = "__all__";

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

function certKey(item: TrustedCertificateItem): string {
  return item.partition + "|" + item.origin + "|" + item.fingerprint;
}

/** Runs one revoke at a time and reads the list again. Resolves to null once every target is gone, else to the reason. */
async function runRevoke(
  busyKey: string,
  targets: ReadonlyArray<TrustedCertificateItem>,
  revoke: (bridge: NonNullable<ReturnType<typeof readCertTrustBridge>>) => Promise<unknown>,
): Promise<string | null> {
  const bridge = readCertTrustBridge();
  if (!bridge || state.busyKey !== null || state.loading) return webT("settings.certTrust.revokeFailed");
  emit({ ...state, busyKey, error: null });
  try {
    await revoke(bridge);
    const items = [...(await bridge.list())];
    emit({ loaded: true, loading: false, busyKey: null, items, error: null });
    // The bridge answers false, without throwing, when it kept a certificate.
    const left = new Set(items.map(certKey));
    return targets.some((item) => left.has(certKey(item))) ? webT("settings.certTrust.revokeFailed") : null;
  } catch (err) {
    emit({ ...state, busyKey: null });
    return err instanceof Error ? err.message : String(err);
  }
}

function revokeSingle(item: TrustedCertificateItem): Promise<string | null> {
  return runRevoke(certKey(item), [item], (bridge) =>
    bridge.revoke({ partition: item.partition, origin: item.origin, fingerprint: item.fingerprint }),
  );
}

function revokeAll(): Promise<string | null> {
  return runRevoke(ALL_KEY, state.items, (bridge) => bridge.revokeAll());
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

const CONFIRM_DANGER_BUTTON: CSSProperties = {
  ...SECONDARY_BUTTON,
  border: "1px solid var(--goat2-danger-border, var(--signal-danger))",
  color: "var(--goat2-danger, var(--signal-danger))",
};

const CONFIRM_INSET_STYLE: CSSProperties = {
  borderTop: "1px solid " + LINE,
  display: "flex",
  flexDirection: "column",
  gap: 8,
  paddingTop: 8,
};

/** Whether the open bar answers this Escape: a dialog or menu holding the key goes first, and a field outside the bar
 * keeps its own Escape (an API key input clears itself). */
function confirmBarOwnsEscape(bar: HTMLElement | null, event: KeyboardEvent): boolean {
  if (!bar || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return false;
  const target = event.target instanceof Element ? event.target : null;
  if (target && !bar.contains(target) && target.closest("input, textarea, select, [contenteditable=true]")) return false;
  for (const owner of document.querySelectorAll(ESCAPE_OWNER_SELECTOR)) {
    if (owner.contains(bar) || isNonBlockingOverlay(owner)) continue;
    if (owner.getAttribute("aria-modal") === "true" || (target && owner.contains(target))) return false;
  }
  return true;
}

/** Focus after a confirmed action took its trigger away: only when the bar still had it, never from where the person went. */
export function focusAfterConfirm(target: HTMLElement | null, scope: HTMLElement | null): void {
  const at = document.activeElement;
  if (at === null || at === document.body || scope?.contains(at)) target?.focus();
}

/** The inline confirmation before a destructive settings action (certificates here, voice API keys in
 * LiveVoiceByokCard): neutral box and Cancel, danger only on the button that acts. It is an alertdialog so SettingsNav,
 * whose window listener runs first, leaves Escape to it instead of closing Settings. */
export function InlineConfirmBar({
  prompt,
  confirmLabel,
  cancelLabel,
  busy,
  error,
  inset = false,
  onConfirm,
  onCancel,
}: {
  readonly prompt: string;
  readonly confirmLabel: string;
  readonly cancelLabel: string;
  readonly busy: boolean;
  readonly error: string | null;
  /** Inside a box that already has a border: a hairline above instead of a second box. */
  readonly inset?: boolean;
  readonly onConfirm: () => void;
  readonly onCancel: () => void;
}) {
  const promptId = useId();
  const barRef = useRef<HTMLDivElement | null>(null);
  const cancel = () => {
    if (!busy) onCancel();
  };
  useEscapeLayer({
    tier: "overlayPanel",
    enabled: true,
    claims: (event) => confirmBarOwnsEscape(barRef.current, event),
    onEscape: cancel,
  });
  // aria-disabled keeps the focused button focused while the action runs.
  return (
    <div
      ref={barRef}
      role="alertdialog"
      aria-labelledby={promptId}
      data-inline-confirm=""
      style={inset ? CONFIRM_INSET_STYLE : SUBTLE_BOX_STYLE}
    >
      <div id={promptId} style={{ ...text(12, INK), maxWidth: "65ch" }}>
        {prompt}
      </div>
      {error ? (
        <div role="alert" style={text(12, "var(--goat2-danger, var(--signal-danger))")}>
          {error}
        </div>
      ) : null}
      <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
        <button
          type="button"
          autoFocus
          data-inline-confirm-cancel=""
          aria-disabled={busy}
          onClick={cancel}
          style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
        >
          {cancelLabel}
        </button>
        <button
          type="button"
          data-inline-confirm-accept=""
          aria-disabled={busy}
          onClick={() => {
            if (!busy) onConfirm();
          }}
          style={{ ...CONFIRM_DANGER_BUTTON, ...disabledStyle(busy) }}
        >
          {confirmLabel}
        </button>
      </div>
    </div>
  );
}

interface RevokeConfirm {
  readonly key: string;
  readonly error: string | null;
}

export function CertTrustSettingsCard() {
  const t = useWebT();
  const bridge = readCertTrustBridge();
  const snap = useSyncExternalStore(subscribe, snapshot, snapshot);
  const [confirm, setConfirm] = useState<RevokeConfirm | null>(null);
  const cardRef = useRef<HTMLDivElement | null>(null);
  const titleRef = useRef<HTMLHeadingElement | null>(null);
  if (!bridge) return null;

  const working = snap.loading || snap.busyKey !== null;
  const toggleConfirm = (key: string) =>
    setConfirm((open) => (open?.key === key ? null : { key, error: null }));
  const confirmBar = (key: string, prompt: string, revoke: () => Promise<string | null>) =>
    confirm?.key === key ? (
      <InlineConfirmBar
        prompt={prompt}
        confirmLabel={t("settings.certTrust.confirmRevoke")}
        cancelLabel={t("settings.certTrust.cancel")}
        busy={working}
        error={confirm.error}
        inset={key !== ALL_KEY}
        onCancel={() => {
          setConfirm(null);
          const triggers = cardRef.current?.querySelectorAll<HTMLElement>("[data-cert-trust-trigger]") ?? [];
          for (const trigger of triggers) {
            if (trigger.dataset.certTrustTrigger === key) trigger.querySelector("button")?.focus();
          }
        }}
        onConfirm={() => {
          setConfirm({ key, error: null });
          void revoke().then((error) => {
            if (error !== null) {
              setConfirm((open) => (open?.key === key ? { key, error } : open));
              return;
            }
            setConfirm(null);
            focusAfterConfirm(titleRef.current, cardRef.current);
          });
        }}
      />
    ) : null;

  return (
    <div
      ref={cardRef}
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
            <h3 ref={titleRef} tabIndex={-1} style={{ margin: 0, outline: "none", fontSize: 14, fontWeight: 600, color: "var(--fg-primary)" }}>
              {t("settings.certTrust.title")}
            </h3>
            <p style={{ margin: 0, ...text(13, MUTED) }}>
              {t("settings.certTrust.description")}
            </p>
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
            <Button
              disabled={working}
              onClick={() => {
                setConfirm(null);
                void refreshCertTrustApprovals();
              }}
            >
              {t("settings.certTrust.refresh")}
            </Button>
            {snap.items.length > 0 ? (
              <span data-cert-trust-trigger={ALL_KEY}>
                <Button disabled={working} onClick={() => toggleConfirm(ALL_KEY)}>
                  {t("settings.certTrust.revokeAll")}
                </Button>
              </span>
            ) : null}
          </div>
        </div>

        {snap.items.length > 0 ? confirmBar(ALL_KEY, t("settings.certTrust.confirmAllPrompt"), revokeAll) : null}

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
              const key = certKey(item);
              return (
                <div
                  key={key}
                  data-cert-trust-row={item.origin}
                  style={{
                    display: "flex",
                    flexDirection: "column",
                    gap: 8,
                    padding: "8px 10px",
                    borderRadius: 8,
                    border: "1px solid var(--border-subtle)",
                    backgroundColor: "var(--surface-code-well)",
                  }}
                >
                  <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
                    <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
                      <span style={{ fontSize: 13, fontWeight: 500, color: "var(--fg-primary)", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                        {item.origin}
                      </span>
                      <span style={{ fontSize: 12, fontFamily: "var(--font-mono)", color: "var(--fg-muted)", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                        {item.fingerprint}
                      </span>
                    </div>
                    <span data-cert-trust-trigger={key} style={{ flexShrink: 0 }}>
                      <Button disabled={working} onClick={() => toggleConfirm(key)}>
                        {t("settings.certTrust.revoke")}
                      </Button>
                    </span>
                  </div>
                  {confirmBar(key, t("settings.certTrust.confirmPrompt", { origin: item.origin }), () => revokeSingle(item))}
                </div>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
}
