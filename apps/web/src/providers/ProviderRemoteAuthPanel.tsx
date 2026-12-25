// Remote & headless provider sign-in helpers and UI components (extracted from ProviderDetail.tsx to
// stay well under the file-size ratchet while matching GOAT 2's Recessed Precision surface tokens).
import "../i18n/groups/providers.ts";
import { hasDesktopOpener, openInDesktopBrowser } from "../auth/signInTab.ts";
import { getWebLocale, useWebT } from "../i18n/index.ts";
import { safeHttpUrl } from "../lib/safeHttpUrl.ts";
import { SignInTranscript, TerminalLineInput } from "./SignInTerminal.tsx";
import { Button, FAINT, INK, MUTED, Row, text } from "./ui.tsx";
import type { ProviderAuthState } from "./wire.ts";

export type BrowserOpenOutcome = "opened" | "blocked";

/**
 * Open a provider sign-in URL in the system browser (Electron IPC bridge) or a new browser tab,
 * reporting explicitly when the OS or popup blocker refused it so the UI never silently swallows
 * browser-open failures on headless or restricted environments.
 */
export async function openProviderAuthUrl(url: string): Promise<BrowserOpenOutcome> {
  const safe = safeHttpUrl(url);
  if (!safe) return "blocked";
  if (hasDesktopOpener()) {
    return (await openInDesktopBrowser(safe)) ? "opened" : "blocked";
  }
  try {
    const tab = window.open(safe, "_blank");
    if (tab !== null) {
      try {
        tab.opener = null;
      } catch {
        // Cross-origin opener assignment may throw in strict sandboxes; tab still opened.
      }
      return "opened";
    }
    return "blocked";
  } catch {
    return "blocked";
  }
}

export function flowAcceptsCallback(flow: ProviderAuthState | null | undefined): boolean {
  const step = flow?.interaction;
  if (!step) return false;
  if (step.type === "browser" && step.acceptsCallback === true) return true;
  if (step.type === "terminal" && step.acceptsCallback === true) return true;
  return false;
}

export function flowSignInUrl(flow: ProviderAuthState | null | undefined): string | null {
  if (!flow) return null;
  if (flow.authorizationUrl) return flow.authorizationUrl;
  const step = flow.interaction;
  if (step?.type === "browser" || step?.type === "deviceCode") return step.url;
  return null;
}

/**
 * Recessed status panel shown during remote provider sign-in or whenever browser auto-open is
 * blocked. Explains target machine, loopback relay status (active / portBusy / unsupported), and
 * browser-open fallback without side accent bars or raw hex colors.
 */
export function RemoteAuthStatusCard({
  remoteMachineLabel,
  loopbackRelay,
  browserBlocked,
}: {
  remoteMachineLabel: string | null;
  loopbackRelay: ProviderAuthState["loopbackRelay"];
  browserBlocked: boolean;
}) {
  const tr = useWebT();
  const relayMessage =
    loopbackRelay === "active"
      ? tr("providers.auth.relayActive", { machine: remoteMachineLabel ?? tr("providers.detail.thisMac") })
      : loopbackRelay === "portBusy"
        ? tr("providers.auth.relayPortBusy")
        : loopbackRelay === "unsupported"
          ? tr("providers.auth.relayUnsupported")
          : null;

  if (!remoteMachineLabel && !relayMessage && !browserBlocked) return null;

  return (
    <div
      data-provider-remote-auth=""
      data-loopback-relay={loopbackRelay ?? undefined}
      style={{
        display: "flex",
        flexDirection: "column",
        gap: 6,
        padding: "10px 12px",
        borderRadius: "var(--radius-control)",
        backgroundColor: "var(--goat2-surface-recessed, rgba(128, 128, 128, 0.06))",
        boxShadow: "var(--goat2-border-strong, rgba(128, 128, 128, 0.22)) 0px 0px 0px 1px inset",
      }}
    >
      {remoteMachineLabel ? (
        <div style={text(12, INK, 500)}>
          {tr("providers.auth.remoteTarget", { machine: remoteMachineLabel })}
        </div>
      ) : null}
      {relayMessage ? <div style={text(12, MUTED)}>{relayMessage}</div> : null}
      {browserBlocked ? (
        <div role="alert" data-browser-open-blocked="" style={text(12, INK, 500)}>
          {tr("providers.auth.browserOpenFailed")}
        </div>
      ) : null}
    </div>
  );
}

/**
 * Manual callback URL paste fallback (works for both `browser` and `terminal` interactions whose
 * `acceptsCallback === true`, on Desktop, Web, and remote SSH/headless hosts).
 */
export function ManualCallbackPasteBox({
  value,
  busy,
  onChange,
  onSubmit,
}: {
  value: string;
  busy: boolean;
  onChange: (next: string) => void;
  onSubmit: () => void;
}) {
  const tr = useWebT();
  return (
    <div data-provider-callback="" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
      <div style={text(12, MUTED)}>{tr("providers.auth.callbackHint")}</div>
      <div style={{ alignItems: "center", display: "flex", gap: 8 }}>
        <TerminalLineInput
          label={tr("providers.auth.callbackAria")}
          placeholder={tr("providers.auth.callbackPlaceholder")}
          value={value}
          onChange={onChange}
          onSend={onSubmit}
        />
        <Button actionId="complete-sign-in" disabled={busy || !value.trim()} onClick={onSubmit}>
          {tr("providers.auth.finish")}
        </Button>
      </div>
    </div>
  );
}

/**
 * Alternative sign-in method buttons surfaced right beneath a failed or cancelled sign-in so users
 * on headless servers can immediately switch to setup-token, device code, or API key.
 */
export function FailedAuthAlternatives({
  methods,
  busy,
  onSelect,
}: {
  methods: ReadonlyArray<{ id: string; name: string }>;
  busy: boolean;
  onSelect: (methodId: string) => void;
}) {
  const tr = useWebT();
  if (methods.length <= 1) return null;
  return (
    <div data-failed-auth-alternatives="" style={{ display: "flex", flexDirection: "column", gap: 6, paddingTop: 6 }}>
      <div style={text(12, FAINT)}>{tr("providers.auth.tryAlternative")}</div>
      <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
        {methods.map((m) => (
          <Button key={m.id} disabled={busy} onClick={() => onSelect(m.id)}>
            {m.name}
          </Button>
        ))}
      </div>
    </div>
  );
}

/** A credentials step (v1 ProviderAuthInteraction credentials): secret fields are password inputs; values live only in
 * this component until they are sent once with provider_auth_respond. */
export function CredentialsForm({ fields, values, onChange }: {
  fields: ReadonlyArray<{ name: string; label: string; secret: boolean }>;
  values: Record<string, string>;
  onChange: (v: Record<string, string>) => void;
}) {
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
      {fields.map((f) => (
        <Row key={f.name} label={f.label}>
          <input
            aria-label={f.label}
            type={f.secret ? "password" : "text"}
            autoComplete="off"
            value={values[f.name] ?? ""}
            onChange={(ev) => onChange({ ...values, [f.name]: ev.target.value })}
            style={{
              all: "unset",
              boxSizing: "border-box",
              width: "100%",
              height: 28,
              paddingInline: 8,
              borderRadius: "calc(var(--radius-control) - 2px)",
              boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
              ...text(13),
            }}
          />
        </Row>
      ))}
    </div>
  );
}

export function formatAuthClockTime(iso: string) {
  const d = new Date(iso);
  return Number.isNaN(d.getTime())
    ? iso
    : d.toLocaleTimeString(getWebLocale(), { hour: "numeric", minute: "2-digit" });
}

export { SignInTranscript };
