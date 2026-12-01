import { useEffect, useRef, useState, type CSSProperties, type KeyboardEvent as ReactKeyboardEvent } from "react";
import type { FleetHostControlMode } from "./fleetHelpers";

const FONT = '"SF Pro", system-ui, sans-serif';
const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";

const textStyle = (size: number, line: number, color: string, weight?: number): CSSProperties => ({
  boxSizing: "border-box",
  color,
  fontFamily: FONT,
  fontSize: size,
  lineHeight: `${line}px`,
  ...(weight === undefined ? {} : { fontWeight: weight, fontVariationSettings: `"wght" ${weight}` }),
});

export interface FleetHostMenuProps {
  readonly machineId: string;
  readonly machineLabel: string;
  readonly controlMode: FleetHostControlMode;
  readonly onToggleCordon: (machineId: string) => void;
  readonly onToggleDrain: (machineId: string) => void;
  readonly onOpenSettings?: ((machineId: string) => void) | undefined;
}

export function FleetHostMenu(props: FleetHostMenuProps) {
  const { machineId, machineLabel, controlMode, onToggleCordon, onToggleDrain, onOpenSettings } = props;
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- dismiss host overflow menu on outside pointerdown or Escape key
  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: MouseEvent) => {
      if (rootRef.current !== null && !rootRef.current.contains(event.target as Node)) {
        setOpen(false);
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        setOpen(false);
        triggerRef.current?.focus();
      }
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    document.addEventListener("keydown", onKeyDown, true);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
      document.removeEventListener("keydown", onKeyDown, true);
    };
  }, [open]);

  const handleMenuKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    const items = [...(menuRef.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]') ?? [])];
    if (items.length === 0) return;
    event.preventDefault();
    const index = items.findIndex((item) => item === document.activeElement);
    const delta = event.key === "ArrowDown" ? 1 : -1;
    const nextIndex = index < 0 ? 0 : (index + delta + items.length) % items.length;
    items[nextIndex]?.focus();
  };

  const isCordoned = controlMode === "cordoned";
  const isDraining = controlMode === "draining";

  const itemStyle: CSSProperties = {
    all: "unset",
    alignItems: "center",
    borderRadius: 6,
    boxSizing: "border-box",
    cursor: "pointer",
    display: "flex",
    justifyContent: "space-between",
    gap: 10,
    paddingBlock: 6,
    paddingInline: 9,
    width: "100%",
    whiteSpace: "nowrap",
    ...textStyle(12, 16, INK, 500),
  };

  return (
    <div
      ref={rootRef}
      style={{ position: "relative", display: "inline-flex", flexShrink: 0 }}
      onClick={(event) => event.stopPropagation()}
    >
      <button
        ref={triggerRef}
        type="button"
        aria-label={`More actions for ${machineLabel}`}
        aria-haspopup="menu"
        aria-expanded={open}
        data-fleet-host-menu-trigger={machineId}
        onClick={(event) => {
          event.stopPropagation();
          setOpen((current) => !current);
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

      {open ? (
        <div
          ref={menuRef}
          role="menu"
          aria-label={`Actions for ${machineLabel}`}
          data-fleet-host-menu={machineId}
          onKeyDown={handleMenuKeyDown}
          style={{
            backgroundColor: "var(--goat2-popover, #FFFFFF)",
            borderRadius: 10,
            boxShadow: "var(--goat2-shadow-popover, #0000001A 0px 12px 32px), var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
            boxSizing: "border-box",
            display: "flex",
            flexDirection: "column",
            gap: 2,
            minWidth: 164,
            padding: 4,
            position: "absolute",
            right: 0,
            top: "calc(100% + 4px)",
            zIndex: 30,
          }}
        >
          <button
            type="button"
            role="menuitem"
            data-fleet-action="cordon"
            className="hover:bg-[var(--goat2-surface-muted,#F3F3F3)] focus-visible:bg-[var(--goat2-surface-muted,#F3F3F3)]"
            style={itemStyle}
            onClick={() => {
              onToggleCordon(machineId);
              setOpen(false);
            }}
          >
            <span>{isCordoned ? "Uncordon" : "Cordon"}</span>
          </button>
          <button
            type="button"
            role="menuitem"
            data-fleet-action="drain"
            className="hover:bg-[var(--goat2-surface-muted,#F3F3F3)] focus-visible:bg-[var(--goat2-surface-muted,#F3F3F3)]"
            style={itemStyle}
            onClick={() => {
              onToggleDrain(machineId);
              setOpen(false);
            }}
          >
            <span>{isDraining ? "Cancel drain" : "Drain"}</span>
          </button>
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
                style={itemStyle}
                onClick={() => {
                  setOpen(false);
                  onOpenSettings(machineId);
                }}
              >
                <span>Settings…</span>
              </button>
            </>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
