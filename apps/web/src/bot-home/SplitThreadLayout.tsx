// The bot chat with a thread open beside it. The layout owns the split's one 36px header (title, Switch, Width, Open full,
// Close), so those controls work while the pane's chunk loads or when it fails. The chat stays mounted throughout. Under
// 880px the thread takes the whole area and the header offers Back. The width is a setting of this device: pixels, or
// "half", which follows the window.
import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { HintTooltip } from "../HintTooltip.tsx";
import { useWebT } from "../i18n/index.ts";
import { useStableCallback } from "../lib/useLatest.ts";
import { usePanelAnimationRow } from "../panelAnimations.ts";
import { matchPaneChord, paneChordLabel, SPLIT_PICKER_KEYS, withShortcut } from "../split/paneChords.ts";
import { SplitDivider } from "../split/SplitDivider.tsx";
import { BackIcon, CheckIcon, CloseIcon, OpenFullIcon, SwitchIcon, WidthIcon } from "../split/splitIcons.tsx";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { observeResize } from "../uiHelpersEntry.ts";
import "./splitThread.css";

const STORAGE_KEY = "goat2.botHome.splitThreadPane.width";
const PANE_ID = "bot-home-split-thread-pane";
const MIN = 400;
const DEFAULT = 560;
const WIDE = 720;
const MAIN_MIN = 480;
const NARROW_BELOW = 880;
const HALF = "half";

type PreferredWidth = number | typeof HALF;
type Side = "main" | "split";

const clamp = (width: number, max: number) => Math.min(Math.max(MIN, width), Math.max(MIN, max));
const platform = () => (typeof navigator === "undefined" ? "" : navigator.platform);

function initialWidth(): PreferredWidth {
  try {
    const stored = localStorage.getItem(STORAGE_KEY);
    if (stored === HALF) return HALF;
    const width = Number(stored);
    return Number.isFinite(width) && width >= MIN ? width : DEFAULT;
  } catch { return DEFAULT; }
}

/** rowRef: the row the chat and the panel share (a stable callback, read once), which caps the width of a panel that
 * resizes itself. */
export function SplitThreadLayout({ chat, panel, split, chatAway = false, title = null, onSwitch, onOpenFull, onClose, rowRef, navigationKey = "" }: {
  readonly chat: ReactNode;
  readonly panel: ReactNode;
  readonly split: boolean;
  /** True when a docked right panel is maximized: collapses the chat column to 0 while keeping it mounted. */
  readonly chatAway?: boolean | undefined;
  /** The split thread's title; null while its card is not known. */
  readonly title?: string | null;
  readonly onSwitch?: (() => void) | undefined;
  readonly onOpenFull?: (() => void) | undefined;
  readonly onClose: () => void;
  readonly rowRef?: ((row: HTMLDivElement | null) => void) | undefined;
  /** The bot on screen. Its docked panel slides when the person opens it, and stands still when they come to this bot. */
  readonly navigationKey?: string | undefined;
}) {
  const t = useWebT();
  const panelAnimation = usePanelAnimationRow(navigationKey);
  const container = useRef<HTMLDivElement>(null);
  const [containerWidth, setContainerWidth] = useState<number | null>(null);
  const [preferred, setPreferred] = useState<PreferredWidth>(initialWidth);
  const [preview, setPreview] = useState<number | null>(null);
  // The side the person works in. A thread that has just opened is the one they asked for.
  const [active, setActive] = useState<Side>("split");
  const [wasSplit, setWasSplit] = useState(split);
  if (wasSplit !== split) {
    setWasSplit(split);
    setActive("split");
  }
  // ratchet-allow react-effect-hooks -- synchronizes layout with the actual available container size.
  useEffect(() => {
    const node = container.current;
    if (!node) return;
    const update = () => setContainerWidth(node.getBoundingClientRect().width);
    update();
    return observeResize(node, update);
  }, []);
  const narrow = split && containerWidth !== null && containerWidth < NARROW_BELOW;
  const room = containerWidth ?? MAIN_MIN + DEFAULT;
  const max = Math.max(MIN, Math.round(room - MAIN_MIN));
  const width = Math.round(clamp(preview ?? (preferred === HALF ? room / 2 : preferred), max));
  const commit = (next: PreferredWidth) => {
    const value = next === HALF ? HALF : Math.round(clamp(next, max));
    setPreview(null);
    setPreferred(value);
    try { localStorage.setItem(STORAGE_KEY, String(value)); } catch { /* storage can be unavailable */ }
  };
  const focusSide = (side: Side) => {
    const area = container.current?.querySelector<HTMLElement>(side === "main" ? "[data-split-main]" : "[data-split-thread-pane]");
    setActive(side);
    if (!area) return;
    // The composer first. One that waits for a decision takes no focus, so the next control of that side does.
    const composer = area.querySelector<HTMLElement>('[data-testid="composer-editor"]');
    for (const target of [composer, ...area.querySelectorAll<HTMLElement>("button, input, [tabindex='0']")]) {
      target?.focus();
      if (area.contains(document.activeElement)) return;
    }
  };
  const onChord = useStableCallback((event: globalThis.KeyboardEvent) => {
    if (!split || narrow || event.defaultPrevented) return;
    const chord = matchPaneChord(event, platform());
    if (chord === null || chord.kind === "swap") return;
    if (event.target instanceof Element && event.target.closest('[role="dialog"], [role="alertdialog"]')) return;
    if (chord.kind === "equalize") commit(HALF);
    else if (chord.direction === "left") focusSide("main");
    else if (chord.direction === "right") focusSide("split");
    else return;
    event.preventDefault();
    event.stopImmediatePropagation();
  });
  // The chords listen on the window for the row's life, in the capture phase, so a composer never sees them.
  const [attachRow] = useState(() => (row: HTMLDivElement | null) => {
    if (row === null) return;
    container.current = row;
    rowRef?.(row);
    window.addEventListener("keydown", onChord, true);
    return () => {
      window.removeEventListener("keydown", onChord, true);
      container.current = null;
      rowRef?.(null);
    };
  });
  const marks = (side: Side) => split && !narrow ? {
    "data-pane-focused": active === side ? "true" : "false",
    onPointerDownCapture: () => setActive(side),
    onFocusCapture: () => setActive(side),
  } : {};
  const hideMain = narrow || chatAway;
  return <div ref={attachRow} data-split-layout="" {...panelAnimation.attributes} style={{ ...panelAnimation.style, display: "flex", flex: 1, minWidth: 0, minHeight: 0, position: "relative" }}>
    <div data-split-main="" data-chat-column-maximized-away={chatAway ? "true" : undefined} {...marks("main")} inert={hideMain || undefined} aria-hidden={hideMain || undefined} style={{ display: "flex", flex: chatAway ? "none" : 1, minWidth: 0, minHeight: 0, overflow: chatAway ? "clip" : undefined, visibility: hideMain ? "hidden" : undefined, width: chatAway ? 0 : undefined }}>{chat}</div>
    {split ? <div data-split-panel="" {...marks("split")} style={{ display: "flex", flexDirection: "column", flex: "none", minHeight: 0, width: narrow ? "100%" : width, position: narrow ? "absolute" : "relative", inset: narrow ? 0 : undefined, background: "var(--goat2-canvas)" }} onKeyDown={(event) => {
      if (event.key !== "Escape" || event.defaultPrevented || isImeComposingEvent(event)) return;
      if ((event.target as Element).closest('[role="dialog"], [role="menu"], [data-slot="popover-popup"], [data-slot="select-popup"]')) return;
      event.preventDefault(); event.stopPropagation(); onClose();
    }}>
      {narrow ? null : <SplitDivider edge line="vertical" label={t("split.resize")} controls={PANE_ID} value={width} min={MIN} max={max} direction={-1} step={16} largeStep={64}
        onPreview={setPreview} onCancel={() => setPreview(null)} onCommit={commit} onEqualize={() => commit(HALF)} data={{ "data-resize-handle": "vertical" }} />}
      <section id={PANE_ID} role="complementary" data-split-thread-pane="" className="split-thread-pane" aria-label={t("split.open")}>
        <header className="split-thread-header" data-split-header="">
          {narrow
            ? <button autoFocus type="button" className="split-thread-back" onClick={onClose}><BackIcon />{t("split.back")}</button>
            : <span className="goat2-pane-dot" data-on={active === "split" ? "true" : "false"} aria-hidden="true" />}
          <strong className="split-thread-title">{title ?? t("split.open")}</strong>
          <span className="goat2-pane-actions" data-quiet={!narrow && active !== "split" ? "true" : undefined}>
            {onSwitch ? <PaneButton label={t("split.switch")} hint={withShortcut(t("split.switch"), paneChordLabel(SPLIT_PICKER_KEYS, platform()))} action="switch" onClick={onSwitch}><SwitchIcon /></PaneButton> : null}
            {narrow ? null : <WidthMenu preferred={preferred} onChoose={commit} />}
            {onOpenFull ? <PaneButton label={t("split.full")} action="full" onClick={onOpenFull}><OpenFullIcon /></PaneButton> : null}
            {narrow ? null : <PaneButton label={t("split.close")} hint={withShortcut(t("split.close"), "Esc")} action="close" onClick={onClose}><CloseIcon /></PaneButton>}
          </span>
        </header>
        {panel}
      </section>
    </div> : panel}
  </div>;
}

/** A header action. The second click of a double-click is dropped, so it never reaches what slides under the pointer. */
function PaneButton({ label, hint = label, action, onClick, children }: {
  readonly label: string; readonly hint?: string; readonly action: string; readonly onClick: () => void; readonly children: ReactNode;
}) {
  return (
    <HintTooltip label={hint} side="bottom">
      <button type="button" className="goat2-pane-btn" aria-label={label} data-split-action={action} onClick={(event) => { if (event.detail <= 1) onClick(); }}>{children}</button>
    </HintTooltip>
  );
}

function WidthMenu({ preferred, onChoose }: { readonly preferred: PreferredWidth; readonly onChoose: (width: PreferredWidth) => void }) {
  const t = useWebT();
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const close = () => { setOpen(false); trigger.current?.focus(); };
  const choices = [
    { value: HALF, label: t("split.equal"), detail: "50/50" },
    { value: MIN, label: t("split.narrow"), detail: MIN + " px" },
    { value: DEFAULT, label: t("split.default"), detail: DEFAULT + " px" },
    { value: WIDE, label: t("split.wide"), detail: WIDE + " px" },
  ] as const;
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (isImeComposingEvent(event)) return;
    if (event.key === "Escape") { event.preventDefault(); event.stopPropagation(); close(); return; }
    const items = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="menuitemradio"]'));
    const index = items.indexOf(document.activeElement as HTMLButtonElement);
    const next = event.key === "ArrowDown" ? (index + 1) % items.length : event.key === "ArrowUp" ? (index + items.length - 1) % items.length : event.key === "Home" ? 0 : event.key === "End" ? items.length - 1 : -1;
    if (next >= 0) { event.preventDefault(); event.stopPropagation(); items[next]?.focus(); }
  };
  return (
    <span className="split-thread-width" onBlur={(event) => { if (!event.currentTarget.contains(event.relatedTarget)) setOpen(false); }}>
      <HintTooltip label={open ? null : t("split.paneWidth")} side="bottom">
        <button ref={trigger} type="button" className="goat2-pane-btn" aria-label={t("split.paneWidth")} aria-haspopup="menu" aria-expanded={open} data-split-action="width" onClick={() => setOpen(!open)}><WidthIcon /></button>
      </HintTooltip>
      {open ? <div role="menu" aria-label={t("split.paneWidth")} className="goat2-menu split-thread-width-menu" onKeyDown={onKeyDown}>
        {choices.map(({ value, label, detail }, index) => (
          <button key={value} autoFocus={index === 0} role="menuitemradio" aria-checked={preferred === value} type="button" className="goat2-menu-item" data-split-width={value} onClick={() => { onChoose(value); close(); }}>
            <span>{label}</span><span className="split-thread-width-value">{detail}</span>
            <span className="split-thread-width-check">{preferred === value ? <CheckIcon /> : null}</span>
          </button>
        ))}
      </div> : null}
    </span>
  );
}
