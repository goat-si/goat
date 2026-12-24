import { useId, useRef, useState, type CSSProperties, type FormEvent } from "react";
import { HintTooltip } from "../../HintTooltip.tsx";
import { HostErrorText } from "../../i18n/HostErrorText";
import { useWebT } from "../../i18n/index.ts";
import { FAINT, INK, LINE, MUTED, text } from "../../providers/ui.tsx";
import { useImeSafeFormProps } from "../../ui-state/imeForm.ts";
import {
  disabledStyle,
  INPUT_STYLE,
  MONO_TEXT,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  StatusPill,
} from "../projects/styles.tsx";
import type { GateScriptTest } from "@goat2/contracts-rs";
import type { GateScriptTestInput, RoutineEntry, RoutinesMutationResult } from "./types.ts";

const FIELD_STYLE: CSSProperties = {
  display: "flex",
  flexDirection: "column",
  gap: 5,
  minWidth: 0,
};

const COMMAND_STYLE: CSSProperties = {
  ...INPUT_STYLE,
  ...MONO_TEXT,
  minHeight: 88,
  resize: "vertical",
  lineHeight: 1.5,
};

const OUTPUT_STYLE: CSSProperties = {
  ...MONO_TEXT,
  ...text(12, MUTED),
  margin: 0,
  maxHeight: 160,
  overflow: "auto",
  overflowWrap: "anywhere",
  whiteSpace: "pre-wrap",
};

const ERROR_STYLE: CSSProperties = text(12, "var(--signal-danger, var(--goat2-danger, #D83A3A))");

function GateIcon() {
  return (
    <svg aria-hidden="true" width="18" height="18" viewBox="0 0 20 20" fill="none" style={{ flexShrink: 0 }}>
      <rect x="2.75" y="3.25" width="14.5" height="13.5" rx="2" stroke="currentColor" strokeWidth="1.75" />
      <path d="m6 8 2.25 2L6 12" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
      <path d="m11.25 11.75 1.5 1.5 3-3" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

function formatSeconds(ms: number | null | undefined): string {
  if (ms === null || ms === undefined || !Number.isFinite(ms)) return "15";
  return String(ms / 1000);
}

/** Empty input preserves the host default. Otherwise return an integer timeout in the supported range. */
export function parseGateTimeoutSecondsToMs(raw: string): { ok: true; ms: number | null } | { ok: false } {
  const trimmed = raw.trim();
  if (!trimmed) return { ok: true, ms: null };
  const seconds = Number(trimmed);
  if (!Number.isFinite(seconds) || seconds < 0.1 || seconds > 120) return { ok: false };
  const ms = Math.round(seconds * 1000);
  return ms >= 100 && ms <= 120_000 ? { ok: true, ms } : { ok: false };
}

interface GateEditorFieldsProps {
  readonly command: string;
  readonly timeoutSeconds: string;
  readonly onCommandChange: (value: string) => void;
  readonly onTimeoutChange: (value: string) => void;
  readonly disabled: boolean;
  readonly error?: string | null | undefined;
}

function GateEditorFields({ command, timeoutSeconds, onCommandChange, onTimeoutChange, disabled, error }: GateEditorFieldsProps) {
  const t = useWebT();
  const id = useId();
  const commandId = `${id}-command`;
  const timeoutId = `${id}-timeout`;
  return (
    <>
      <div style={text(12, MUTED)}>{t("settings.routines.gate.subtitle")}</div>
      <div style={FIELD_STYLE}>
        <label htmlFor={commandId} style={text(12, INK, 500)}>{t("settings.routines.gate.commandLabel")}</label>
        <textarea
          id={commandId}
          name="gateScript"
          rows={4}
          maxLength={4000}
          value={command}
          disabled={disabled}
          placeholder={t("settings.routines.gate.commandPlaceholder")}
          onChange={(event) => onCommandChange(event.target.value)}
          style={COMMAND_STYLE}
        />
      </div>
      <div style={{ ...FIELD_STYLE, maxWidth: 220 }}>
        <label htmlFor={timeoutId} style={text(12, INK, 500)}>{t("settings.routines.gate.timeoutLabel")}</label>
        <input
          id={timeoutId}
          name="gateTimeoutSeconds"
          type="number"
          inputMode="decimal"
          min="0.1"
          max="120"
          step="0.1"
          value={timeoutSeconds}
          disabled={disabled}
          onChange={(event) => onTimeoutChange(event.target.value)}
          style={{ ...INPUT_STYLE, fontVariantNumeric: "tabular-nums" }}
        />
        <span style={text(12, FAINT)}>{t("settings.routines.gate.timeoutHint")}</span>
      </div>
      <div style={text(12, MUTED)}>{t("settings.routines.gate.fullAccessNote")}</div>
      {error ? <div role="alert" style={ERROR_STYLE}>{error}</div> : null}
    </>
  );
}

interface DisclosureHeaderProps {
  readonly configured: boolean;
  readonly command: string;
  readonly timeoutMs: number | null | undefined;
  readonly expanded: boolean;
  readonly disabled: boolean;
  readonly controlsId: string;
  readonly onToggle: () => void;
}

function DisclosureHeader({ configured, command, timeoutMs, expanded, disabled, controlsId, onToggle }: DisclosureHeaderProps) {
  const t = useWebT();
  return (
    <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0, flexWrap: "wrap" }}>
      <span style={{ display: "inline-flex", alignItems: "center", gap: 7, color: configured ? INK : MUTED }}>
        <GateIcon />
        <span style={text(13, configured ? INK : MUTED, 500)}>
          {configured ? t("settings.routines.gate.configuredBadge") : t("settings.routines.gate.noneSummary")}
        </span>
      </span>
      {configured ? (
        <>
          <HintTooltip label={command}>
            <code
              style={{
                ...MONO_TEXT,
                ...text(12, MUTED),
                minWidth: 0,
                flex: "1 1 180px",
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
            >
              {command}
            </code>
          </HintTooltip>
          <span style={{ ...text(12, MUTED, 500), fontVariantNumeric: "tabular-nums", whiteSpace: "nowrap" }}>
            {t("settings.routines.gate.timeoutBadge", { seconds: formatSeconds(timeoutMs) })}
          </span>
        </>
      ) : <span style={{ flex: "1 1 120px" }} />}
      <button
        type="button"
        aria-expanded={expanded}
        aria-controls={controlsId}
        disabled={disabled}
        onClick={onToggle}
        style={{ ...SECONDARY_BUTTON, ...disabledStyle(disabled) }}
      >
        {expanded
          ? t("settings.routines.gate.collapseAction")
          : configured
            ? t("settings.routines.gate.editAction")
            : t("settings.routines.gate.addAction")}
      </button>
    </div>
  );
}

/** A part of the routine's own card, under a hairline: never a box inside that card (DESIGN.md PHIL-01). */
const GATE_SECTION_STYLE: CSSProperties = {
  borderTop: `1px solid ${LINE}`,
  display: "flex",
  flexDirection: "column",
  gap: 10,
  paddingTop: 12,
};

export interface RoutineGateScriptSectionProps {
  readonly mode: "routine";
  readonly routineId: string;
  readonly gateScript: string | null | undefined;
  readonly gateTimeoutMs: number | null | undefined;
  readonly onSave: (
    id: string,
    input: { gateScript: string | null; gateTimeoutMs: number | null },
  ) => Promise<RoutinesMutationResult<RoutineEntry>>;
  /** Runs the command as it stands in the editor, without running the routine. */
  readonly onTest?: (id: string, input: GateScriptTestInput) => Promise<RoutinesMutationResult<GateScriptTest>>;
  readonly disabled?: boolean;
}

export interface DraftGateScriptSectionProps {
  readonly mode: "draft";
  readonly gateScript: string;
  readonly gateTimeoutSeconds: string;
  readonly onChangeScript: (next: string) => void;
  readonly onChangeTimeoutSeconds: (next: string) => void;
  readonly error?: string | null;
  readonly disabled?: boolean;
}

export type GateScriptSectionProps = RoutineGateScriptSectionProps | DraftGateScriptSectionProps;

/** What a test decided, and what the agent would read. */
function GateTestResult({ tested }: { readonly tested: GateScriptTest }) {
  const t = useWebT();
  const verdict = tested.outcome === "proceed"
    ? t("settings.routines.gate.testProceed")
    : tested.outcome === "skip"
      ? t("settings.routines.gate.testSkip", { reason: tested.reason ?? "" })
      : t("settings.routines.gate.testFailed", { reason: tested.reason ?? "" });
  return (
    <div role="status" data-gate-test={tested.outcome} style={FIELD_STYLE}>
      <div style={tested.outcome === "failed" ? ERROR_STYLE : text(12, INK, 500)}>{verdict}</div>
      {tested.output ? <pre style={OUTPUT_STYLE}>{tested.output}</pre> : null}
    </div>
  );
}

function RoutineGateScriptSection({ routineId, gateScript, gateTimeoutMs, onSave, onTest, disabled = false }: RoutineGateScriptSectionProps) {
  const t = useWebT();
  const imeForm = useImeSafeFormProps();
  const editorId = useId();
  const [savedScript, setSavedScript] = useState(gateScript ?? "");
  const [savedTimeoutMs, setSavedTimeoutMs] = useState<number | null>(gateTimeoutMs ?? null);
  const [command, setCommand] = useState(gateScript ?? "");
  const [timeoutSeconds, setTimeoutSeconds] = useState(formatSeconds(gateTimeoutMs));
  const [expanded, setExpanded] = useState(false);
  const [pending, setPending] = useState<"save" | "clear" | "test" | null>(null);
  const [validationError, setValidationError] = useState<string | null>(null);
  const [hostError, setHostError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [tested, setTested] = useState<GateScriptTest | null>(null);
  const pendingRef = useRef(false);

  const propSyncKey = `${routineId}\0${gateScript ?? ""}\0${gateTimeoutMs ?? ""}`;
  const [seenPropSyncKey, setSeenPropSyncKey] = useState(propSyncKey);
  if (seenPropSyncKey !== propSyncKey) {
    setSeenPropSyncKey(propSyncKey);
    setSavedScript(gateScript ?? "");
    setSavedTimeoutMs(gateTimeoutMs ?? null);
    setCommand(gateScript ?? "");
    setTimeoutSeconds(formatSeconds(gateTimeoutMs));
    setValidationError(null);
    setHostError(null);
    setNotice(null);
    setTested(null);
  }

  const busy = disabled || pending !== null;
  const configured = savedScript.trim().length > 0;

  const toggle = () => {
    if (expanded) {
      setCommand(savedScript);
      setTimeoutSeconds(formatSeconds(savedTimeoutMs));
      setValidationError(null);
      setHostError(null);
    }
    setExpanded((value) => !value);
  };

  /** What the editor holds, or null after saying what is wrong with it. */
  const checkedInput = (): GateScriptTestInput | null => {
    const trimmed = command.trim();
    const timeout = parseGateTimeoutSecondsToMs(timeoutSeconds);
    const nextValidationError = !trimmed
      ? t("settings.routines.gate.commandRequiredError")
      : !timeout.ok
        ? t("settings.routines.gate.timeoutInvalidError")
        : null;
    setValidationError(nextValidationError);
    setHostError(null);
    setNotice(null);
    setTested(null);
    return nextValidationError || !timeout.ok ? null : { gateScript: trimmed, gateTimeoutMs: timeout.ms };
  };

  const test = async () => {
    if (busy || pendingRef.current || !onTest) return;
    const input = checkedInput();
    if (!input) return;
    pendingRef.current = true;
    setPending("test");
    await (async () => {
      try {
        const result = await onTest(routineId, input);
        if (result.ok && result.routine) setTested(result.routine);
        else setHostError((result.ok ? null : result.message) || t("settings.routines.gate.testError"));
      } catch {
        setHostError(t("settings.routines.gate.testError"));
      }
    })().finally(() => {
      pendingRef.current = false;
      setPending(null);
    });
  };

  const save = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (busy || pendingRef.current) return;
    const input = checkedInput();
    if (!input) return;

    pendingRef.current = true;
    setPending("save");
    await (async () => {
      try {
        const result = await onSave(routineId, input);
        if (!result.ok) {
          setHostError(result.message || t("settings.routines.gate.saveFailed"));
          return;
        }
        setSavedScript(input.gateScript);
        setSavedTimeoutMs(input.gateTimeoutMs);
        setCommand(input.gateScript);
        setNotice(t("settings.routines.gate.savedNotice"));
      } catch {
        setHostError(t("settings.routines.gate.saveFailed"));
      }
    })().finally(() => {
      pendingRef.current = false;
      setPending(null);
    });
  };

  const clear = async () => {
    if (busy || pendingRef.current) return;
    pendingRef.current = true;
    setPending("clear");
    setValidationError(null);
    setHostError(null);
    setNotice(null);
    await (async () => {
      try {
        const result = await onSave(routineId, { gateScript: null, gateTimeoutMs: null });
        if (!result.ok) {
          setHostError(result.message || t("settings.routines.gate.saveFailed"));
          return;
        }
        setSavedScript("");
        setSavedTimeoutMs(null);
        setCommand("");
        setTimeoutSeconds("15");
        setNotice(t("settings.routines.gate.removedNotice"));
      } catch {
        setHostError(t("settings.routines.gate.saveFailed"));
      }
    })().finally(() => {
      pendingRef.current = false;
      setPending(null);
    });
  };

  return (
    <section
      aria-label={t("settings.routines.gate.title")}
      data-gate-script-section={routineId}
      style={GATE_SECTION_STYLE}
    >
      <DisclosureHeader
        configured={configured}
        command={savedScript}
        timeoutMs={savedTimeoutMs}
        expanded={expanded}
        disabled={busy}
        controlsId={editorId}
        onToggle={toggle}
      />
      {expanded ? (
        <form
          {...imeForm}
          id={editorId}
          noValidate
          onSubmit={(event) => void save(event)}
          style={{ display: "flex", flexDirection: "column", gap: 10, paddingTop: 10, borderTop: "1px solid var(--border-subtle)" }}
        >
          <GateEditorFields
            command={command}
            timeoutSeconds={timeoutSeconds}
            disabled={busy}
            onCommandChange={(value) => {
              setCommand(value);
              setTested(null);
              setValidationError(null);
              setNotice(null);
            }}
            onTimeoutChange={(value) => {
              setTimeoutSeconds(value);
              setTested(null);
              setValidationError(null);
              setNotice(null);
            }}
            error={validationError}
          />
          {hostError ? <div role="alert" style={ERROR_STYLE}><HostErrorText message={hostError} /></div> : null}
          {notice ? <div role="status" style={text(12, MUTED)}>{notice}</div> : null}
          {tested ? <GateTestResult tested={tested} /> : null}
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <button type="submit" disabled={busy} style={{ ...PRIMARY_BUTTON, ...disabledStyle(busy) }}>
              {pending === "save" ? t("settings.routines.gate.savingButton") : t("settings.routines.gate.saveButton")}
            </button>
            {onTest ? (
              <button type="button" disabled={busy} onClick={() => void test()} style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}>
                {pending === "test" ? t("settings.routines.gate.testingButton") : t("settings.routines.gate.testButton")}
              </button>
            ) : null}
            {configured ? (
              <button
                type="button"
                disabled={busy}
                onClick={() => void clear()}
                style={{ ...SECONDARY_BUTTON, color: "var(--signal-danger, var(--goat2-danger, #D83A3A))", ...disabledStyle(busy) }}
              >
                {pending === "clear" ? t("settings.routines.gate.clearingButton") : t("settings.routines.gate.clearButton")}
              </button>
            ) : null}
            <button type="button" disabled={busy} onClick={toggle} style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}>
              {t("settings.routines.gate.cancelButton")}
            </button>
          </div>
        </form>
      ) : null}
    </section>
  );
}

function DraftGateScriptSection({ gateScript, gateTimeoutSeconds, onChangeScript, onChangeTimeoutSeconds, error, disabled = false }: DraftGateScriptSectionProps) {
  const t = useWebT();
  const editorId = useId();
  const [expanded, setExpanded] = useState(false);
  const timeout = parseGateTimeoutSecondsToMs(gateTimeoutSeconds);
  return (
    <section
      aria-label={t("settings.routines.gate.title")}
      data-gate-script-section="draft"
      style={GATE_SECTION_STYLE}
    >
      <DisclosureHeader
        configured={gateScript.trim().length > 0}
        command={gateScript}
        timeoutMs={timeout.ok ? timeout.ms : null}
        expanded={expanded}
        disabled={disabled}
        controlsId={editorId}
        onToggle={() => setExpanded((value) => !value)}
      />
      {expanded ? (
        <div id={editorId} style={{ display: "flex", flexDirection: "column", gap: 10, paddingTop: 10, borderTop: "1px solid var(--border-subtle)" }}>
          <GateEditorFields
            command={gateScript}
            timeoutSeconds={gateTimeoutSeconds}
            onCommandChange={onChangeScript}
            onTimeoutChange={onChangeTimeoutSeconds}
            disabled={disabled}
            error={error}
          />
          {gateScript.trim() ? <StatusPill label={t("settings.routines.gate.configuredBadge")} /> : null}
        </div>
      ) : null}
    </section>
  );
}

export function GateScriptSection(props: GateScriptSectionProps) {
  return props.mode === "routine"
    ? <RoutineGateScriptSection key={props.routineId} {...props} />
    : <DraftGateScriptSection {...props} />;
}
