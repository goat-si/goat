import { useRef, useState, useSyncExternalStore } from "react";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import { HostErrorText } from "../../i18n/HostErrorText.tsx";
import { useWebT } from "../../i18n/index.ts";
import { useProtectedSecret } from "../../lib/useProtectedSecret.ts";
import { visibleInterval } from "../../lib/visibleInterval.ts";
import { INK, MUTED, text } from "../../providers/ui.tsx";
import { isImeComposingEvent } from "../../ui-state/ime.ts";
import { MONO_TEXT } from "../projects/styles.tsx";
import { readCode } from "./vaultReads.ts";

const everySecond = (onChange: () => void) => visibleInterval(onChange, 1000);
const never = () => () => {};

/** Shorter than the time after which the guard hides a value by itself. */
const LONGEST_MS = 55_000;
/** After the button changes, a second click of a double click still means the old one. */
const SETTLE_MS = 500;

/** The sign-in code of an entry. It goes away when it ends or the window loses the focus, and a new one takes another click. */
export function SecretCode({ id }: { readonly id: string }) {
  const webT = useWebT();
  const client = useOptionalHostClient();
  const guard = useProtectedSecret();
  // Only until the code ends, and never in component state.
  const codeRef = useRef("");
  const asking = useRef(false);
  const changedAt = useRef(Number.NEGATIVE_INFINITY);
  const current = useRef<AbortController | null>(null);
  const [until, setUntil] = useState(0);
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const seconds = useSyncExternalStore(until > 0 ? everySecond : never, () => Math.max(0, Math.ceil((until - Date.now()) / 1000)));
  const isShown = guard.revealed && seconds > 0;
  const isRefused = guard.phase === "masked" && seconds > 0;
  const [dropOnUnmount] = useState(() => () => () => current.current?.abort());
  const [write] = useState(() => (element: HTMLElement | null) => {
    if (element) element.textContent = codeRef.current;
  });

  const show = async () => {
    if (asking.current) return;
    current.current?.abort();
    const own = new AbortController();
    const { signal } = own;
    current.current = own;
    asking.current = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    signal.addEventListener("abort", () => {
      clearTimeout(timer);
      asking.current = false;
      codeRef.current = "";
      changedAt.current = performance.now();
      setUntil(0);
    });
    window.addEventListener("blur", () => own.abort(), { signal });
    document.addEventListener("visibilitychange", () => own.abort(), { signal });
    guard.mask();
    setCopied(false);
    setError(null);
    const result = await readCode(client, id);
    if (signal.aborted) return;
    asking.current = false;
    if (!result.ok) {
      own.abort();
      setError(result.message);
      return;
    }
    const end = Math.min(result.value.until, Date.now() + LONGEST_MS);
    codeRef.current = result.value.code;
    timer = setTimeout(() => {
      own.abort();
      guard.mask();
    }, end - Date.now());
    changedAt.current = performance.now();
    setUntil(end);
    guard.toggleReveal();
  };

  const message = isRefused ? webT("settings.secrets.error.codeNotShown") : error;
  return (
    <div ref={dropOnUnmount} data-secret-code={id} style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8 }}>
      <span role="status">
        {isShown ? <span ref={write} data-secret-code-value="" style={{ ...text(15, INK, 600), ...MONO_TEXT, letterSpacing: "0.12em" }} /> : null}
      </span>
      {isShown ? <span role="timer" style={{ ...text(12, MUTED), fontVariantNumeric: "tabular-nums" }}>{webT("settings.secrets.code.left", { seconds })}</span> : null}
      {/* One button for both, so that the focus stays on it. */}
      <button type="button" data-secret-btn="secondary" className="goat2-vault-quiet" aria-disabled={!guard.armed} onKeyDown={(event) => {
        // A held Enter key would show the code and then copy it again and again.
        if (event.key === "Enter" && event.repeat && !isImeComposingEvent(event)) event.preventDefault();
      }} onClick={() => {
        if (!guard.armed || performance.now() - changedAt.current < SETTLE_MS) return;
        if (isShown) void guard.copyProtectedValue(codeRef.current).then(setCopied);
        else void show();
      }}>
        {webT(!isShown ? "settings.secrets.code.show" : copied ? "settings.secrets.code.copied" : "settings.secrets.code.copy")}
      </button>
      {message ? <span role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}><HostErrorText message={message} /></span> : null}
    </div>
  );
}
