// The boot surface React draws until the workspace can: the same GOAT mark and hairline index.html paints before the
// bundle loads (its <style> owns the goat-boot classes), so a launch, a host that has not answered yet and a Desktop
// update restart all look like one calm screen. React's first commit replaces the HTML copy in the same task: the
// clock below keeps the fade-ins on the page's own timeline, and the motion controller (motion/motionClock.ts) puts the
// infinite hairline sweep on start time 0 like every ambient loop, so the handoff neither blinks nor jumps.
import { useState, type CSSProperties, type ReactNode } from "react";
import { startWebLanguage } from "../i18n.tsx";
import { useWebT } from "../i18n/index.ts";
import { GoatWordmark } from "../components/GoatWordmark.tsx";

export type BootPhase = "starting" | "connecting";

const PHASE_LABEL = {
  starting: "app.boot.starting",
  connecting: "app.boot.connecting",
} as const satisfies Record<BootPhase, string>;

/** Aligns the boot fade-ins with page load (time 0), where the HTML copy started them. Read once per mount. */
export function useBootClock(): CSSProperties {
  const [clock] = useState(() => ({ "--goat-boot-t": `${-Math.round(performance.now())}ms` }) as CSSProperties);
  return clock;
}

/** The mark and, while work is under way, the indeterminate hairline. */
export function BootStage({ busy = true }: { readonly busy?: boolean }) {
  return (
    <div className="goat-boot-stage" aria-hidden="true">
      <GoatWordmark className="goat-boot-mark" />
      {busy ? <div className="goat-boot-line" data-boot-line="" /> : null}
    </div>
  );
}

/**
 * Full-window boot screen. A phase names what GOAT is waiting for (shown after a short delay, so a fast boot never
 * flashes text) and, when the wait passes 15 seconds, offers to try again: retry when the caller has one (a page opened
 * with ?host=...#token= must not reload, the token was scrubbed from its address), else a reload. Without a phase it
 * is the bare mark.
 * Everything but the mark sits in BootBelow, so the mark keeps the exact spot the HTML copy painted it in.
 */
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
  startWebLanguage();
  const t = useWebT();
  const clock = useBootClock();
  return (
    <div className="goat-boot" data-boot-shell="react" data-boot-phase={phase ?? ""} aria-busy={busy} style={clock}>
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
