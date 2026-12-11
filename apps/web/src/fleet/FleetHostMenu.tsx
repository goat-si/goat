import { useEffect, useRef, useState, type CSSProperties, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { createPortal } from "react-dom";
import { useWebT } from "../i18n/index.ts";
import { v1PortalRoot } from "../popup/base-ui/portalRoot.ts";
import type { FleetHostControlMode } from "./fleetHelpers";

const FONT = '"SF Pro", system-ui, sans-serif';
const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";
const FAINT = "var(--goat2-faint, #8F8F8F)";

const textStyle = (size: number, line: number, color: string, weight?: number): CSSProperties => ({
  boxSizing: "border-box",
  color,
  fontFamily: FONT,
  fontSize: size,
  lineHeight: `${line}px`,
  ...(weight === undefined ? {} : { fontWeight: weight, fontVariationSettings: `"wght" ${weight}` }),
});

interface MenuCoords {
  readonly right: number;
  readonly top?: number | undefined;
  readonly bottom?: number | undefined;
}

// Tallest menu: cordon, drain and finish drain with "unavailable" captions, a separator and Settings.
const ESTIMATED_MENU_HEIGHT = 188;
const VIEWPORT_MARGIN = 8;

function computeMenuCoords(trigger: HTMLButtonElement | null): MenuCoords {
  if (trigger === null || typeof window === "undefined") {
    return { top: 48, right: 16 };
  }
  const rect = trigger.getBoundingClientRect();
  const vw = window.innerWidth || 1024;
  const vh = window.innerHeight || 768;
  const right = Math.max(VIEWPORT_MARGIN, Math.round(vw - rect.right));
  const spaceBelow = vh - rect.bottom;
  if (spaceBelow < ESTIMATED_MENU_HEIGHT + VIEWPORT_MARGIN && rect.top > ESTIMATED_MENU_HEIGHT) {
    return {
      right,
      bottom: Math.max(VIEWPORT_MARGIN, Math.round(vh - rect.top + 4)),
    };
  }
  return {
    right,
    top: Math.max(VIEWPORT_MARGIN, Math.min(vh - VIEWPORT_MARGIN, Math.round(rect.bottom + 4))),
  };
}

export interface FleetHostMenuProps {
  readonly machineId: string;
  readonly machineLabel: string;
  readonly controlMode: FleetHostControlMode;
  /** Wired when the host supports cordon; undefined renders the action honestly disabled. */
  readonly onToggleCordon?: ((machineId: string) => void) | undefined;
  /** Wired when the host supports drain; undefined renders the action honestly disabled. */
  readonly onToggleDrain?: ((machineId: string) => void) | undefined;
  /** Finishes a draining machine; shown only while draining, undefined renders it honestly disabled. */
  readonly onFinishDrain?: ((machineId: string) => void) | undefined;
  readonly onOpenSettings?: ((machineId: string) => void) | undefined;
  readonly onSshRecovery?: (() => void) | undefined;
  readonly hidden?: boolean | undefined;
  readonly onHideMachine?: ((machineId: string, hidden: boolean) => void) | undefined;
  /** Opens the decommission dialog (#4437); undefined leaves the action out (this machine, or no live host). */
  readonly onDecommission?: ((machineId: string) => void) | undefined;
}

export function FleetHostMenu(props: FleetHostMenuProps) {
  const webT = useWebT();
  const { machineId, machineLabel, controlMode, onToggleCordon, onToggleDrain, onFinishDrain, onOpenSettings } = props;
  const [open, setOpen] = useState(false);
  const [coords, setCoords] = useState<MenuCoords>({ top: 48, right: 16 });
  const rootRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- focus opened portaled host menu and dismiss on outside click, Escape, or viewport resize
  useEffect(() => {
    if (!open) return;
    const menuEl = menuRef.current;
    if (menuEl !== null) {
      const firstEnabled = menuEl.querySelector<HTMLButtonElement>('[role="menuitem"]:not([disabled])');
      (firstEnabled ?? menuEl).focus();
    }
    const onPointerDown = (event: MouseEvent) => {
      const target = event.target as Node | null;
      if (target === null) return;
      if (rootRef.current?.contains(target) || menuRef.current?.contains(target)) return;
      setOpen(false);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        setOpen(false);
        triggerRef.current?.focus();
      }
    };
    const onResize = () => {
      setCoords(computeMenuCoords(triggerRef.current));
    };
    const onScroll = () => {
      setOpen(false);
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    document.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("resize", onResize);
    window.addEventListener("scroll", onScroll, true);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
      document.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("resize", onResize);
      window.removeEventListener("scroll", onScroll, true);
    };
  }, [open]);

  const handleMenuKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    const enabledItems = [
      ...(menuRef.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not([disabled])') ?? []),
    ];
    if (enabledItems.length === 0) return;
    if (event.key === "Home") {
      event.preventDefault();
      enabledItems[0]?.focus();
      return;
    }
    if (event.key === "End") {
      event.preventDefault();
      enabledItems[enabledItems.length - 1]?.focus();
      return;
    }
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    const index = enabledItems.findIndex((item) => item === document.activeElement);
    const delta = event.key === "ArrowDown" ? 1 : -1;
    const nextIndex =
      index < 0
        ? delta > 0
          ? 0
          : enabledItems.length - 1
        : (index + delta + enabledItems.length) % enabledItems.length;
    enabledItems[nextIndex]?.focus();
  };

  const toggleMenu = () => {
    if (open) {
      setOpen(false);
      return;
    }
    setCoords(computeMenuCoords(triggerRef.current));
    setOpen(true);
  };

  const canCordon = onToggleCordon !== undefined;
  const canDrain = onToggleDrain !== undefined;
  const canFinishDrain = onFinishDrain !== undefined;
  const isCordoned = controlMode === "cordoned";
  const isDraining = controlMode === "draining";
  const isDrained = controlMode === "drained";
  const drainLabel = isDraining
    ? webT("fleet.controls.cancelDrain")
    : isDrained
      ? webT("fleet.controls.resumeHost")
      : webT("fleet.controls.drain");

  const itemStyle = (enabled: boolean): CSSProperties => ({
    all: "unset",
    alignItems: "flex-start",
    borderRadius: 6,
    boxSizing: "border-box",
    cursor: enabled ? "pointer" : "default",
    display: "flex",
    flexDirection: "column",
    gap: 1,
    opacity: enabled ? 1 : 0.55,
    paddingBlock: 6,
    paddingInline: 9,
    width: "100%",
    whiteSpace: "nowrap",
    ...textStyle(12, 16, enabled ? INK : MUTED, 500),
  });

  const menuContent = open ? (
    <div
      ref={menuRef}
      tabIndex={-1}
      role="menu"
      aria-label={webT("fleet.menu.ariaLabel", { name: machineLabel })}
      data-fleet-menu=""
      data-fleet-host-menu={machineId}
      onKeyDown={handleMenuKeyDown}
      onClick={(event) => event.stopPropagation()}
      style={{
        backgroundColor: "var(--goat2-popover, #FFFFFF)",
        borderRadius: 10,
        boxShadow:
          "var(--goat2-shadow-popover, #0000001A 0px 12px 32px), var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
        boxSizing: "border-box",
        display: "flex",
        flexDirection: "column",
        gap: 2,
        minWidth: 192,
        outline: "none",
        padding: 4,
        pointerEvents: "auto",
        position: "fixed",
        right: coords.right,
        ...(coords.top !== undefined ? { top: coords.top } : {}),
        ...(coords.bottom !== undefined ? { bottom: coords.bottom } : {}),
        zIndex: 60,
      }}
    >
      <button
        type="button"
        role="menuitem"
        disabled={!canCordon}
        aria-disabled={!canCordon || undefined}
        data-fleet-action="cordon"
        className={
          canCordon
            ? "hover:bg-[var(--goat2-surface-muted,#F3F3F3)] focus-visible:bg-[var(--goat2-surface-muted,#F3F3F3)]"
            : undefined
        }
        style={itemStyle(canCordon)}
        onClick={() => {
          if (!onToggleCordon) return;
          onToggleCordon(machineId);
          setOpen(false);
          triggerRef.current?.focus();
        }}
      >
        <span>{isCordoned ? webT("fleet.controls.uncordon") : webT("fleet.controls.cordon")}</span>
        {!canCordon ? <span style={textStyle(11, 14, FAINT)}>{webT("fleet.controls.hostCommandUnavailable")}</span> : null}
      </button>

      <button
        type="button"
        role="menuitem"
        disabled={!canDrain}
        aria-disabled={!canDrain || undefined}
        data-fleet-action="drain"
        className={
          canDrain
            ? "hover:bg-[var(--goat2-surface-muted,#F3F3F3)] focus-visible:bg-[var(--goat2-surface-muted,#F3F3F3)]"
            : undefined
        }
        style={itemStyle(canDrain)}
        onClick={() => {
          if (!onToggleDrain) return;
          onToggleDrain(machineId);
          setOpen(false);
          triggerRef.current?.focus();
        }}
      >
        <span>{drainLabel}</span>
        {!canDrain ? <span style={textStyle(11, 14, FAINT)}>{webT("fleet.controls.hostCommandUnavailable")}</span> : null}
      </button>

      {isDraining ? (
        <button
          type="button"
          role="menuitem"
          disabled={!canFinishDrain}
          aria-disabled={!canFinishDrain || undefined}
          data-fleet-action="finish-drain"
          className={
            canFinishDrain
              ? "hover:bg-[var(--goat2-surface-muted,#F3F3F3)] focus-visible:bg-[var(--goat2-surface-muted,#F3F3F3)]"
              : undefined
          }
          style={itemStyle(canFinishDrain)}
          onClick={() => {
            if (!onFinishDrain) return;
            onFinishDrain(machineId);
            setOpen(false);
            triggerRef.current?.focus();
          }}
        >
          <span>{webT("fleet.controls.finishDrain")}</span>
          {!canFinishDrain ? (
            <span style={textStyle(11, 14, FAINT)}>{webT("fleet.controls.hostCommandUnavailable")}</span>
          ) : null}
        </button>
      ) : null}

      {onOpenSettings ? (
        <>
          <div
            role="separator"
            style={{
              backgroundColor: "var(--goat2-border, #ECECEC)",
              height: 1,
              marginBlock: 3,
              marginInline: 4,
            }}
          />
          <button
            type="button"
            role="menuitem"
            data-fleet-action="settings"
            className="hover:bg-[var(--goat2-surface-muted,#F3F3F3)] focus-visible:bg-[var(--goat2-surface-muted,#F3F3F3)]"
            style={itemStyle(true)}
            onClick={() => {
              setOpen(false);
              onOpenSettings(machineId);
            }}
          >
            <span>{webT("fleet.menu.settings")}</span>
          </button>
        </>
      ) : null}
      {props.onSshRecovery ? (
        <button type="button" role="menuitem" data-fleet-action="ssh-recovery"
          className="hover:bg-[var(--surface-hover)] focus-visible:bg-[var(--surface-hover)]"
          style={itemStyle(true)} onClick={() => { setOpen(false); triggerRef.current?.focus(); props.onSshRecovery?.(); }}>
          {webT("fleet.recovery.action")}
        </button>
      ) : null}
      {props.onHideMachine ? (
        <button type="button" role="menuitem" data-fleet-action="visibility"
          className="hover:bg-[var(--surface-hover)] focus-visible:bg-[var(--surface-hover)]"
          style={itemStyle(true)} onClick={() => { props.onHideMachine?.(machineId, !props.hidden); setOpen(false); triggerRef.current?.focus(); }}>
          {webT(props.hidden ? "fleet.visibility.show" : "fleet.visibility.hide")}
        </button>
      ) : null}
      {props.onDecommission ? (
        <button type="button" role="menuitem" data-fleet-action="decommission"
          className="hover:bg-[var(--surface-hover)] focus-visible:bg-[var(--surface-hover)]"
          style={{ ...itemStyle(true), color: "var(--signal-danger, var(--goat2-danger, #D83A3A))" }}
          onClick={() => { setOpen(false); props.onDecommission?.(machineId); }}>
          {webT("fleet.decommission.menu")}
        </button>
      ) : null}
    </div>
  ) : null;

  return (
    <div
      ref={rootRef}
      style={{ position: "relative", display: "inline-flex", flexShrink: 0 }}
      onClick={(event) => event.stopPropagation()}
    >
      <button
        ref={triggerRef}
        type="button"
        aria-label={webT("fleet.menu.moreActionsAria", { name: machineLabel })}
        aria-haspopup="menu"
        aria-expanded={open}
        data-fleet-host-menu-trigger={machineId}
        onClick={(event) => {
          event.stopPropagation();
          toggleMenu();
        }}
        className="bg-transparent transition-colors hover:bg-[var(--goat2-surface-muted,#F3F3F3)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
        style={{
          alignItems: "center",
          border: "none",
          borderRadius: 6,
          boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
          boxSizing: "border-box",
          color: MUTED,
          cursor: "pointer",
          display: "inline-flex",
          height: 26,
          justifyContent: "center",
          padding: 0,
          width: 28,
        }}
      >
        <span aria-hidden style={{ fontSize: 15, lineHeight: 1, letterSpacing: "0.02em" }}>
          ⋯
        </span>
      </button>

      {menuContent === null
        ? null
        : typeof document !== "undefined"
          ? createPortal(menuContent, v1PortalRoot())
          : menuContent}
    </div>
  );
}
