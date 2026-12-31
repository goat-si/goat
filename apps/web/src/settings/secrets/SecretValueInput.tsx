import { useRef, useState, type RefObject } from "react";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import type { ProtectedSecretController } from "../../lib/useProtectedSecret.ts";
import { MUTED, text } from "../../providers/ui.tsx";
import { disabledStyle, INPUT_STYLE, SECONDARY_BUTTON, SELECT_STYLE } from "../projects/styles.tsx";
import { generateValue } from "./generateValue.ts";

interface SecretValueProps {
  /** The value stands in this input only, never in component state. */
  readonly inputRef: RefObject<HTMLInputElement | null>;
  readonly guard: ProtectedSecretController;
  readonly disabled: boolean;
}

/** The input of a value that is written once, and the button that shows what was typed. */
export function SecretValueInput({ inputRef, guard, disabled, id, name, placeholder, isInvalid, describedBy, rowId, onInput }: SecretValueProps & {
  readonly id: string;
  readonly name: string;
  readonly placeholder: string;
  readonly isInvalid: boolean;
  readonly describedBy?: string;
  /** The entry whose value is replaced. */
  readonly rowId?: string;
  readonly onInput: () => void;
}) {
  const webT = useWebT();
  const cannotShow = disabled || (!guard.revealed && !guard.armed);
  return (
    <>
      <input
        ref={inputRef}
        id={id}
        name={name}
        type={guard.revealed ? "text" : "password"}
        autoComplete="new-password"
        spellCheck={false}
        data-secret-input={rowId === undefined ? "" : undefined}
        data-secret-rotate-input={rowId}
        data-protected-secret={guard.phase}
        disabled={disabled}
        placeholder={placeholder}
        aria-invalid={isInvalid}
        aria-describedby={describedBy}
        onCopy={(event) => event.preventDefault()}
        onCut={(event) => event.preventDefault()}
        onInput={onInput}
        style={{ ...INPUT_STYLE, flex: rowId === undefined ? "1 1 200px" : "1 1 240px", minWidth: 0 }}
      />
      <button
        type="button"
        data-secret-btn="secondary"
        data-protected-arming={!guard.revealed && !guard.armed ? "true" : undefined}
        aria-label={webT(guard.revealed ? "secret.action.hideSecretAria" : "secret.action.showSecretAria")}
        aria-pressed={guard.revealed}
        disabled={cannotShow}
        onClick={guard.toggleReveal}
        style={{ ...SECONDARY_BUTTON, ...disabledStyle(cannotShow) }}
      >
        {webT(guard.revealed ? "secret.action.hide" : "secret.action.show")}
      </button>
    </>
  );
}

const KINDS = [
  { length: 24, withSymbols: true },
  { length: 16, withSymbols: true },
  { length: 32, withSymbols: false },
  { length: 64, withSymbols: false },
] as const;

const STATUS_TEXT = {
  generated: "settings.secrets.generator.hint",
  copied: "settings.secrets.code.copied",
  failed: "settings.secrets.generator.copyFailed",
} as const satisfies Readonly<Record<string, WebTranslationKey>>;

/** Fills the input with a random value. That value can be copied until it is changed or cleared, because it is not shown again later. */
export function SecretValueGenerator({ inputRef, guard, disabled, onGenerate }: SecretValueProps & { readonly onGenerate: () => void }) {
  const webT = useWebT();
  const [kind, setKind] = useState(0);
  const [status, setStatus] = useState<keyof typeof STATUS_TEXT | null>(null);
  const [round, setRound] = useState(0);
  const latest = useRef(0);
  const generate = () => {
    const input = inputRef.current;
    const chosen = KINDS[kind];
    if (!input || !chosen) return;
    input.value = generateValue(chosen.length, chosen.withSymbols);
    latest.current += 1;
    // Setting the value sends no event, so the next one is a change by the person or by the form that clears it.
    input.addEventListener("input", () => {
      latest.current += 1;
      setStatus(null);
    }, { once: true });
    setRound((count) => count + 1);
    setStatus("generated");
    onGenerate();
  };
  const copy = async () => {
    const value = inputRef.current?.value;
    if (!value || !guard.armed || disabled) return;
    const own = latest.current;
    const isCopied = await guard.copyProtectedValue(value);
    if (own !== latest.current) return;
    setRound((count) => count + 1);
    setStatus(isCopied ? "copied" : "failed");
  };
  const cannotCopy = disabled || !guard.armed;
  return (
    <>
      <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
        <button type="button" data-secret-btn="secondary" disabled={disabled} onClick={generate} style={{ ...SECONDARY_BUTTON, ...disabledStyle(disabled) }}>
          {webT("settings.secrets.generator.generate")}
        </button>
        <select className="goat2-select" name="generatedKind" aria-label={webT("settings.secrets.generator.kind")} value={kind} disabled={disabled}
          onChange={(event) => setKind(Number(event.target.value))} style={{ ...SELECT_STYLE, height: 32, padding: "5px 28px 5px 9px" }}>
          {KINDS.map(({ length, withSymbols }, index) => (
            <option key={length} value={index}>{webT(withSymbols ? "settings.secrets.generator.withSymbols" : "settings.secrets.generator.plain", { length })}</option>
          ))}
        </select>
        {/* Never disabled: a person who comes back from the site keeps the focus here. */}
        {status ? (
          <button type="button" data-secret-btn="secondary" aria-disabled={cannotCopy} style={{ ...SECONDARY_BUTTON, ...disabledStyle(cannotCopy) }} onClick={() => void copy()}>
            {webT("settings.secrets.generator.copy")}
          </button>
        ) : null}
      </div>
      {/* The key makes the same message announced again. */}
      <div role="status" style={text(12, MUTED)}>{status ? <span key={round}>{webT(STATUS_TEXT[status])}</span> : null}</div>
    </>
  );
}
