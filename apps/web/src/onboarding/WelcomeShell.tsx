import { useEffect, useRef, useState, type ReactNode } from "react";
import { V1BotFaceAt } from "../surfaces.ts";
import { XIcon } from "../solarEntry.ts";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import "./onboarding.css";

// A layer that holds focus on its own: a dialog, a menu or a listbox. One opened while the welcome flow is up (the
// Add a machine dialog, a picker) sits above it and keeps its focus; one already on the page belongs to the background.
const FOCUS_LAYER = '[role="dialog"], [role="alertdialog"], [aria-modal="true"], [role="menu"], [role="listbox"]';

export function WelcomeShell({ children, stage, machineName, onClose }: { readonly children: ReactNode; readonly stage: number; readonly machineName?: string | null | undefined; readonly onClose?: () => void }) {
  const t = useWebT();
  const dialog = useRef<HTMLDivElement>(null);
  const previousFocus = useRef(document.activeElement as HTMLElement | null);
  const [waking, setWaking] = useState(() => stage === 0 && !window.matchMedia?.("(prefers-reduced-motion: reduce)").matches);
  // oxlint-disable-next-line goat/react-effect-budget -- Clear the browser timer that wakes the greeting face on unmount.
  useEffect(() => {
    if (!waking) return;
    const timer = window.setTimeout(() => setWaking(false), 800);
    return () => window.clearTimeout(timer);
  }, [waking]);
  // oxlint-disable-next-line goat/react-effect-budget -- Keep DOM focus inside the modal while it is open (a step change removes the focused control, issue 5616) and restore it when the modal closes.
  useEffect(() => {
    const node = dialog.current;
    node?.focus();
    if (!node) return () => previousFocus.current?.focus();
    const background = new Set(document.querySelectorAll(FOCUS_LAYER));
    background.delete(node);
    // Focus is lost when it sits on nothing (body after its control was removed) or on the background.
    const lost = (element: Element | null): boolean => {
      if (element === null || element === document.body || element === document.documentElement) return true;
      if (node.contains(element)) return false;
      const layer = element.closest(FOCUS_LAYER);
      return layer === null || background.has(layer);
    };
    const reclaim = () => node.focus({ preventScroll: true });
    const onFocusIn = (event: FocusEvent) => {
      if (event.target instanceof Element && lost(event.target)) reclaim();
    };
    const observer = new MutationObserver(() => {
      if (lost(document.activeElement)) reclaim();
    });
    document.addEventListener("focusin", onFocusIn, true);
    observer.observe(document.body, { childList: true, subtree: true });
    return () => {
      observer.disconnect();
      document.removeEventListener("focusin", onFocusIn, true);
      previousFocus.current?.focus();
    };
  }, []);
  return <div className="welcome-backdrop">
    <div className="welcome-shell" role="dialog" aria-modal="true" aria-label={t("welcome.flow.dialog")} tabIndex={-1} ref={dialog}
      onKeyDown={(event) => {
        if (event.key === "Escape" && !isImeComposingEvent(event) && !event.defaultPrevented && (event.target as HTMLElement).closest('[role="dialog"]') === event.currentTarget) { event.preventDefault(); event.stopPropagation(); onClose?.(); return; }
        if (event.key !== "Tab" || event.defaultPrevented || (event.target as HTMLElement).closest('[role="dialog"]') !== event.currentTarget) return;
        const focusable = [...event.currentTarget.querySelectorAll<HTMLElement>('button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), a[href], [tabindex="0"]')];
        const first = focusable[0]; const last = focusable[focusable.length - 1];
        if (!first || !last) { event.preventDefault(); return; }
        if (event.shiftKey && (document.activeElement === first || document.activeElement === event.currentTarget)) { event.preventDefault(); last.focus(); }
        else if (!event.shiftKey && document.activeElement === last) { event.preventDefault(); first.focus(); }
      }}>
      {onClose ? <button type="button" className="welcome-close" aria-label={t("settings.projects.close")} onClick={onClose}><XIcon size={16} aria-hidden="true" /></button> : null}
      <div className="welcome-constellation">
        <div className="welcome-orbit" />
        <div className="welcome-goat"><V1BotFaceAt shape="round" color="slate" main size={100} place="header" state={stage === 0 && waking ? "sleeping" : stage === 4 ? "finished" : "idle"} /><span>{t("welcome.flow.goat")}</span></div>
        {stage > 0 && machineName ? <span className="welcome-machine">{t("welcome.flow.thisMachine", { name: machineName })}</span> : null}
      </div>
      <div className="welcome-content" aria-label={t("welcome.flow.conversation")}>{children}</div>
    </div>
  </div>;
}
