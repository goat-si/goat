// Match the mark and hairline in index.html. Use the page clock for fades and motionClock's
// zero start time for the sweep so React can take over without restarting either animation.
import { useState, type CSSProperties, type ReactNode } from "react";
import { useWebT } from "../i18n/index.ts";
import { GoatWordmark } from "../components/GoatWordmark.tsx";

export type BootPhase = "starting" | "connecting";

const PHASE_LABEL = {
  starting: "app.boot.starting",
  connecting: "app.boot.connecting",
} as const satisfies Record<BootPhase, string>;

/** When the wait on screen began, by the page's clock: the page load at the first start, where the HTML copy began. */
let waitStart = 0;
let screens = 0;
let lastGoneAt: number | null = null;
/** Boot screens that follow each other within this time are one wait: another cause or client, or a frame between two. */
const SAME_WAIT_MS = 1_000;

function waitedMs(): number {
  const now = performance.now();
  if (screens === 0 && lastGoneAt !== null && now - lastGoneAt > SAME_WAIT_MS) waitStart = now;
  return now - waitStart;
}

function countScreen(node: HTMLDivElement | null) {
  if (!node) return;
  screens += 1;
  return () => {
    screens -= 1;
    lastGoneAt = performance.now();
  };
}

/** Aligns the boot fade-ins and the late text with the start of this wait. Read once per mount. */
function useBootClock(): CSSProperties {
  const [clock] = useState(() => ({ "--goat-boot-t": `${-Math.round(waitedMs())}ms` }) as CSSProperties);
  return clock;
}

export function BootStage({ busy = true }: { readonly busy?: boolean }) {
  return (
    <div className="goat-boot-stage" aria-hidden="true">
      <GoatWordmark className="goat-boot-mark" />
      {busy ? <div className="goat-boot-line" data-boot-line="" /> : null}
    </div>
  );
}

// Delay phase text to avoid a flash on fast boots. BootBelow keeps the mark in its original position.
// After 15 seconds, prefer the caller's retry. Reloading a host link loses its scrubbed token.
export function BootScreen({
  phase,
  busy = true,
  children,
  retry,
}: {
  readonly phase?: BootPhase;
  readonly busy?: boolean;
  readonly children?: ReactNode;
  readonly retry?: (() => void) | undefined;
}) {
  const t = useWebT();
  const clock = useBootClock();
  return (
    <div className="goat-boot" data-boot-shell="react" data-boot-phase={phase ?? ""} aria-busy={busy} ref={countScreen} style={clock}>
      <BootStage busy={busy} />
      <BootBelow>
        {phase ? <p className="goat-boot-text" role="status">{t(PHASE_LABEL[phase])}</p> : null}
        {children}
        {phase ? (
          <div className="goat-boot-late" data-boot-stalled="">
            <p className="goat-boot-text">{t("app.boot.slow")}</p>
            <button type="button" className="goat-boot-button" data-boot-retry="" onClick={retry ?? (() => window.location.reload())}>
              {t("app.boot.retry")}
            </button>
          </div>
        ) : null}
      </BootBelow>
    </div>
  );
}

/** The column under the centred mark: status copy, diagnostics and recovery actions. */
export function BootBelow({ children }: { readonly children?: ReactNode }) {
  return <div className="goat-boot-below">{children}</div>;
}
