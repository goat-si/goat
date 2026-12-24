import { useId, useState, type CSSProperties, type FormEvent } from "react";
import type { AppEventAttemptOutcome, AppEventAttemptView } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import type { HostClient } from "../../host/client.ts";
import type { WebLocale } from "../../i18n/index.ts";
import { HostErrorText } from "../../i18n/HostErrorText.tsx";
import { FAINT, INK, MUTED, text } from "../../providers/ui.tsx";
import {
  INPUT_STYLE,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  StatusPill,
  SUBTLE_BOX_STYLE,
  disabledStyle,
  type PillTone,
} from "../projects/styles.tsx";
import { listAppEventAttempts, testAppEventTask } from "./appEventHost.ts";
import type { RoutinesCopy } from "./copy.ts";
import { formatRoutineTimestamp } from "./types.ts";
import { useImeSafeFormProps } from "../../ui-state/imeForm.ts";

const OUTCOME_TONES: Readonly<Record<AppEventAttemptOutcome, PillTone>> = {
  started: "ready",
  joined: "info",
  filtered: "muted",
  duplicate: "muted",
  skipped: "muted",
  rejected: "warn",
  failed: "danger",
};

const DRAWER_STYLE: CSSProperties = {
  backgroundColor: "var(--surface-popover)",
  borderLeft: "1px solid var(--border-subtle)",
  boxShadow: "var(--goat2-overlay-shadow-dialog)",
  boxSizing: "border-box",
  display: "flex",
  flexDirection: "column",
  gap: 14,
  height: "100%",
  marginLeft: "auto",
  maxWidth: "100%",
  overflowY: "auto",
  padding: 20,
  width: 440,
};

export interface AppEventAttemptsDrawerProps {
  readonly scheduledTaskId: string;
  readonly title: string;
  readonly locale: WebLocale;
  readonly copy: RoutinesCopy;
  readonly onClose: () => void;
  readonly hostClient?: HostClient | null;
  readonly initialAttempts?: readonly AppEventAttemptView[];
  readonly initialLoadState?: "ready" | "disconnected" | "unavailable" | "error";
}

export function AppEventAttemptsDrawer({
  scheduledTaskId,
  title,
  locale,
  copy,
  onClose,
  hostClient: hostClientProp,
  initialAttempts = [],
  initialLoadState = "ready",
}: AppEventAttemptsDrawerProps) {
  const imeForm = useImeSafeFormProps();
  const contextHostClient = useOptionalHostClient();
  const hostClient = hostClientProp === undefined ? contextHostClient : hostClientProp;
  const idPrefix = useId();
  const [attempts, setAttempts] = useState<readonly AppEventAttemptView[]>(initialAttempts);
  const [loadState, setLoadState] = useState<"loading" | "ready" | "disconnected" | "unavailable" | "error">(initialLoadState);
  const [testText, setTestText] = useState("");
  const [testing, setTesting] = useState(false);
  const [testError, setTestError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const refresh = async () => {
    setLoadState("loading");
    const result = await listAppEventAttempts(hostClient, scheduledTaskId);
    if (result.ok) {
      setAttempts(result.value);
      setLoadState("ready");
    } else {
      setLoadState(result.kind);
    }
  };

  const runTest = async (event: FormEvent) => {
    event.preventDefault();
    if (testing) return;
    setTesting(true);
    setTestError(null);
    setNotice(null);
    const textValue = testText.trim();
    const result = await testAppEventTask(hostClient, scheduledTaskId, textValue || undefined);
    setTesting(false);
    if (result.ok) {
      setAttempts((current) => [result.value, ...current]);
      setLoadState("ready");
      setTestText("");
      setNotice(copy.appEvent.testEventCompleted);
    } else {
      setTestError(result.message ?? copy.appEvent.testEventError);
    }
  };

  const errorText = loadState === "disconnected"
    ? copy.appEvent.attemptsDisconnected
    : loadState === "unavailable"
      ? copy.appEvent.attemptsUnavailable
      : copy.appEvent.attemptsError;

  return (
    <div
      data-app-event-drawer-backdrop=""
      onClick={onClose}
      style={{ position: "fixed", inset: 0, zIndex: 1000, backgroundColor: "var(--goat2-overlay-scrim)" }}
    >
      <section
        role="dialog"
        aria-modal="true"
        aria-labelledby={`${idPrefix}-title`}
        data-app-event-attempts-drawer=""
        style={DRAWER_STYLE}
        onClick={(event) => event.stopPropagation()}
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            event.preventDefault();
            event.stopPropagation();
            onClose();
          }
        }}
      >
        <header style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 12 }}>
          <div style={{ minWidth: 0 }}>
            <h2 id={`${idPrefix}-title`} style={{ ...text(18, INK, 600), margin: 0 }}>
              {copy.appEvent.attemptsTitle(title)}
            </h2>
            <p style={{ ...text(12, MUTED), margin: "4px 0 0" }}>{copy.appEvent.attemptsSubtitle}</p>
          </div>
          <button type="button" autoFocus onClick={onClose} style={SECONDARY_BUTTON}>{copy.closeFormButton}</button>
        </header>

        <form {...imeForm} onSubmit={(event) => void runTest(event)} style={{ ...SUBTLE_BOX_STYLE, gap: 8 }}>
          <label htmlFor={`${idPrefix}-test`} style={text(12, INK, 500)}>{copy.appEvent.testEventLabel}</label>
          <textarea
            id={`${idPrefix}-test`}
            rows={2}
            value={testText}
            disabled={testing}
            placeholder={copy.appEvent.testEventPlaceholder}
            onChange={(event) => setTestText(event.target.value)}
            style={{ ...INPUT_STYLE, resize: "vertical" }}
          />
          <div>
            <button type="submit" disabled={testing} style={{ ...PRIMARY_BUTTON, ...disabledStyle(testing) }}>
              {testing ? copy.appEvent.testEventRunning : copy.appEvent.testEventButton}
            </button>
          </div>
          {testError ? <div role="alert" style={text(12, "var(--signal-danger)")}><HostErrorText message={testError} /></div> : null}
          {notice ? <div role="status" style={text(12, MUTED)}>{notice}</div> : null}
        </form>

        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <span style={text(12, FAINT, 500)}>{copy.appEvent.recentAttemptsLabel}</span>
          <button
            type="button"
            disabled={loadState === "loading"}
            onClick={() => void refresh()}
            style={{ ...SECONDARY_BUTTON, ...disabledStyle(loadState === "loading") }}
          >
            {copy.appEvent.attemptsRefresh}
          </button>
        </div>

        {loadState === "loading" ? (
          <div role="status" style={text(12, MUTED)}>{copy.appEvent.attemptsLoading}</div>
        ) : loadState !== "ready" ? (
          <div role="alert" style={text(12, "var(--signal-danger)")}>{errorText}</div>
        ) : attempts.length === 0 ? (
          <div style={text(12, MUTED)}>{copy.appEvent.attemptsEmpty}</div>
        ) : (
          <ul style={{ listStyle: "none", padding: 0, margin: 0, display: "flex", flexDirection: "column", gap: 8 }}>
            {attempts.map((attempt) => (
              <li key={attempt.id} data-app-event-attempt={attempt.id} style={{ ...SUBTLE_BOX_STYLE, gap: 6 }}>
                <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                  <StatusPill label={copy.appEvent.outcomes[attempt.outcome]} tone={OUTCOME_TONES[attempt.outcome]} />
                  <span style={{ ...text(12, INK, 500), fontFamily: "var(--font-mono)" }}>{attempt.eventType}</span>
                  <time dateTime={attempt.receivedAt} style={{ ...text(12, FAINT), fontVariantNumeric: "tabular-nums" }}>
                    {formatRoutineTimestamp(attempt.receivedAt, locale)}
                  </time>
                </div>
                {attempt.reason ? (
                  <div style={text(12, MUTED)}>{copy.appEvent.attemptReasonLabel}: {attempt.reason}</div>
                ) : null}
                {attempt.summary ? (
                  <div style={{ ...text(12, INK), overflowWrap: "anywhere" }}>{attempt.summary}</div>
                ) : null}
              </li>
            ))}
          </ul>
        )}
      </section>
    </div>
  );
}
