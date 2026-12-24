// Keep or Undo for a theme saved from the studio, with the protection an agent's change has (../AppearanceGuard.tsx): a
// closed shadow root under <html> that theme CSS cannot reach. No answer in 15 seconds means Undo.
import { createRoot } from "react-dom/client";
import { useWebT } from "../../i18n/index.ts";
import { resolveHostOs } from "../../lib/platform.ts";
import { APPEARANCE_GUARD_TAG, buildGuardCss } from "../AppearanceGuard.tsx";

export const TRIAL_SECONDS = 15;

interface Trial {
  readonly name: string;
  readonly onKeep: () => void;
  readonly onUndo: () => void;
}

function TrialBar({ name, seconds, onKeep, onUndo }: Trial & { readonly seconds: number }) {
  const webT = useWebT();
  return (
    <div className="bar" role="alertdialog" aria-live="polite" data-guard="trial">
      <div className="text">
        <span className="title">{webT("themeStudio.trial.title")}</span>
        <span className="detail">{webT("themeStudio.trial.detail", { name, seconds })}</span>
      </div>
      <div className="actions">
        <button type="button" data-guard-action="undo" onClick={onUndo}>
          {webT("themeStudio.trial.undo")}
        </button>
        <button type="button" className="primary" data-guard-action="keep" onClick={onKeep}>
          {webT("themeStudio.trial.keep")}
        </button>
      </div>
    </div>
  );
}

/** Asks whether to keep the theme on screen. The returned function takes the question away without an answer. */
export function startTrial(trial: Trial, onMount?: (shadow: ShadowRoot) => void): () => void {
  const element = document.createElement(APPEARANCE_GUARD_TAG);
  element.setAttribute("data-theme-trial", "");
  const shadow = element.attachShadow({ mode: "closed" });
  const style = document.createElement("style");
  style.textContent = buildGuardCss(resolveHostOs());
  const container = document.createElement("div");
  shadow.append(style, container);
  document.documentElement.append(element);
  const root = createRoot(container);
  const deadline = Date.now() + TRIAL_SECONDS * 1000;
  let timer: ReturnType<typeof setInterval> | undefined;
  let done = false;
  const end = (answer?: () => void) => {
    if (done) return;
    done = true;
    clearInterval(timer);
    element.remove();
    queueMicrotask(() => root.unmount());
    answer?.();
  };
  const onKeep = () => end(trial.onKeep);
  const onUndo = () => end(trial.onUndo);
  const show = (seconds: number) => root.render(<TrialBar name={trial.name} seconds={seconds} onKeep={onKeep} onUndo={onUndo} />);
  timer = setInterval(() => {
    const left = Math.ceil((deadline - Date.now()) / 1000);
    if (left <= 0) onUndo();
    else show(left);
  }, 250);
  show(TRIAL_SECONDS);
  onMount?.(shadow);
  return () => end();
}
