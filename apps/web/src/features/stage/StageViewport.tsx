// The stage's right 62% (Part 15 P15-4): the live surface the agent drives, its Glow HUD and AppLock.
//
// AppLock (on by default): the person's press, or a typed key (stageKeyYields), inside the viewport yields the surface
// at once. The yield is dispatched in the capture-phase handler of that very event, before any await, so the host
// command leaves in the same task; the stage shows "you're in control" until the host answers and reverts if it
// refused. Once the person holds the surface, input passes through to the picture's live-view control. Resume hands
// it back; the shell's Escape layer runs Stop while focus is in this pane. With AppLock off the viewport is view only: a
// clear layer over the picture takes the pointer, so nothing reaches the surface and nothing yields.
import { useState, type KeyboardEvent, type ReactNode } from "react";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../components/ui/tooltip";
import { STAGE_SURFACE_SHARE, pickStageSurface, stageKeyYields, stageSurfaceYields } from "./stageModel.ts";
import { followStagePictureRect } from "./stagePictureRect.ts";
import { StageGlowHud, type StageRect } from "./StageGlowHud.tsx";
import type { StageCopy, StageHudState, StageIcons, StageSurface } from "./stageTypes.ts";

export interface StageViewportProps {
  readonly copy: StageCopy;
  readonly icons: StageIcons;
  readonly surfaces: ReadonlyArray<StageSurface>;
  readonly selectedId: string | null;
  readonly onSelect: (id: string) => void;
  readonly hud: StageHudState;
  readonly renderPicture: (surface: StageSurface) => ReactNode;
  readonly appLock: boolean;
  readonly onAppLockChange: (on: boolean) => void;
  /** cua.yield for the surface; resolves whether the host granted it. */
  readonly onYield: (surface: StageSurface) => Promise<boolean>;
  readonly onResume: (surface: StageSurface) => void;
  readonly onStop: (surface: StageSurface) => void;
  readonly onExit: () => void;
  /** Lets the shell attach host subscriptions to the pane's lifetime (a React 19 ref with cleanup). */
  readonly paneRef?: ((node: HTMLElement | null) => void | (() => void)) | undefined;
}

const ICON_BUTTON =
  "flex size-7 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground focus-visible:outline focus-visible:outline-2";

function HintButton({ label, hint, children }: { readonly label: string; readonly hint: string; readonly children: ReactNode }) {
  return (
    <Tooltip>
      <TooltipTrigger render={<span className="flex shrink-0" />}>{children}</TooltipTrigger>
      <TooltipPopup side="bottom">{hint || label}</TooltipPopup>
    </Tooltip>
  );
}

export function StageViewport({
  copy,
  icons,
  surfaces,
  selectedId,
  onSelect,
  hud,
  renderPicture,
  appLock,
  onAppLockChange,
  onYield,
  onResume,
  onStop,
  onExit,
  paneRef,
}: StageViewportProps) {
  const [pendingId, setPendingId] = useState<string | null>(null);
  const [rect, setRect] = useState<StageRect | null>(null);
  const selected = pickStageSurface(surfaces, selectedId);
  // Pending: the yield left but the host has not answered; confirmed: the host reports the person holds the surface.
  // Resume appears only once confirmed, so a release can never overtake the yield it would undo.
  const confirmed = selected !== null && selected.yielded;
  const pending = selected !== null && !confirmed && pendingId === selected.id;
  const agentDriving = selected !== null && !confirmed && !pending && (selected.status === "working" || selected.status === "waiting");
  const statusLabel = selected === null ? null : confirmed ? copy.inControl : pending ? copy.yielding : copy.status[selected.status];

  const yieldNow = (): boolean => {
    if (selected === null || !stageSurfaceYields(selected, appLock, pending)) return false;
    const id = selected.id;
    setPendingId(id);
    // The host applies what it granted (a desktop hold, live-view control, a paused device) before onYield settles, so
    // once settled the surface's own yielded flag is the truth, granted or refused.
    void onYield(selected).then(() => setPendingId((current) => (current === id ? null : current)));
    return true;
  };
  const onKeyDownCapture = (event: KeyboardEvent<HTMLDivElement>) => {
    if (!stageKeyYields(event.nativeEvent)) return;
    if (!yieldNow()) return;
    event.preventDefault();
    event.stopPropagation();
  };
  // Created once, so React attaches it once per viewport element (a new ref function each render would re-attach it).
  const [attachViewport] = useState(() => (node: HTMLDivElement | null) => (node ? followStagePictureRect(node, setRect) : undefined));
  const resume = (surface: StageSurface) => {
    setPendingId(null);
    onResume(surface);
  };
  const kindIcon = selected === null ? icons.stage : selected.kind === "desktop" ? icons.desktop : selected.kind === "browser" ? icons.browser : icons.device;

  return (
    <section
      ref={paneRef}
      data-stage-surface-pane=""
      aria-label={copy.region}
      className="flex min-h-0 min-w-0 flex-col border-l border-border"
      style={{ flex: `0 0 ${STAGE_SURFACE_SHARE * 100}%` }}
    >
      <header data-stage-header="" className="shrink-0 border-b border-border text-xs">
        <div className="flex h-10 items-center gap-2 px-3">
          <span aria-hidden="true" className="flex size-4 shrink-0 items-center justify-center text-muted-foreground">{kindIcon}</span>
          {surfaces.length > 1 ? (
            <div role="tablist" aria-label={copy.surfaces} className="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto">
              {surfaces.map((surface) => (
                <button
                  key={surface.id}
                  type="button"
                  role="tab"
                  aria-selected={surface.id === selected?.id}
                  data-stage-surface-tab={surface.kind}
                  onClick={() => onSelect(surface.id)}
                  className={`h-7 max-w-48 shrink-0 truncate rounded-md px-2 font-medium ${surface.id === selected?.id ? "bg-accent text-foreground" : "text-muted-foreground hover:bg-accent"}`}
                >
                  {surface.title}
                </button>
              ))}
            </div>
          ) : (
            <span data-stage-title="" className="min-w-0 flex-1 truncate font-medium text-foreground">{selected?.title ?? copy.region}</span>
          )}
          <HintButton label={copy.appLock} hint={appLock ? copy.appLockOnHint : copy.appLockOffHint}>
            <button
              type="button"
              role="switch"
              aria-checked={appLock}
              data-stage-applock=""
              onClick={() => onAppLockChange(!appLock)}
              className={`flex h-7 shrink-0 items-center gap-1 rounded-md px-2 font-medium ${appLock ? "bg-accent text-foreground" : "text-muted-foreground hover:bg-accent"}`}
            >
              <span aria-hidden="true" className="flex size-3.5 items-center justify-center">{icons.lock}</span>
              {copy.appLock}
            </button>
          </HintButton>
          {selected && confirmed ? (
            <button
              type="button"
              data-stage-resume=""
              onClick={() => resume(selected)}
              className="flex h-7 shrink-0 items-center gap-1 rounded-md border border-border px-2 font-medium text-foreground hover:bg-accent"
            >
              <span aria-hidden="true" className="flex size-3.5 items-center justify-center">{icons.resume}</span>
              {copy.resume}
            </button>
          ) : selected && (agentDriving || pending) ? (
            <HintButton label={copy.stop} hint={copy.stopHint}>
              <button type="button" data-stage-stop="" aria-label={copy.stop} onClick={() => onStop(selected)} className={`${ICON_BUTTON} text-destructive`}>
                {icons.stop}
              </button>
            </HintButton>
          ) : null}
          <HintButton label={copy.exit} hint={copy.exit}>
            <button type="button" data-stage-exit="" aria-label={copy.exit} onClick={onExit} className={ICON_BUTTON}>
              {icons.exit}
            </button>
          </HintButton>
        </div>
        {selected ? (
          <div data-stage-meta="" className="flex min-w-0 items-center gap-2 px-3 pb-2 text-muted-foreground">
            <span data-stage-status={confirmed ? "yielded" : pending ? "yielding" : selected.status} className="shrink-0">
              {statusLabel}
            </span>
            {selected.device ? (
              <span data-stage-device-kind={selected.device.physical ? "physical" : "simulator"} className="shrink-0">
                {selected.device.physical ? copy.physical : copy.simulator}
              </span>
            ) : null}
            {selected.place ? <span className="min-w-0 truncate">{selected.place}</span> : null}
            {selected.ownership ? (
              <span data-stage-boot-badge={selected.ownership} role="note" className="flex min-w-0 items-center gap-1 rounded-md border border-border px-1.5 py-0.5">
                <span aria-hidden="true" className="flex size-3.5 shrink-0 items-center justify-center">{icons.lock}</span>
                <span className="truncate">{selected.ownership === "bootedByYou" ? copy.bootedByYou : copy.yourDevice}</span>
              </span>
            ) : null}
          </div>
        ) : null}
      </header>
      <div
        ref={attachViewport}
        data-stage-viewport=""
        data-stage-applock={appLock ? "on" : "off"}
        tabIndex={0}
        onPointerDownCapture={() => {
          yieldNow();
        }}
        onKeyDownCapture={onKeyDownCapture}
        className="relative min-h-0 flex-1 overflow-hidden p-4 outline-none"
      >
        {selected ? (
          <div data-stage-picture="" className="size-full">{renderPicture(selected)}</div>
        ) : (
          <p data-stage-empty="" className="flex size-full items-center justify-center text-center text-muted-foreground text-xs">{copy.empty}</p>
        )}
        {!appLock && selected ? <div data-stage-view-only="" aria-hidden="true" className="absolute inset-0" /> : null}
        <StageGlowHud rect={rect} hud={hud} active={agentDriving} typingLabel={copy.typing} />
        {confirmed || pending ? (
          <span data-stage-in-control={confirmed ? "confirmed" : "pending"} role="status" className="pointer-events-none absolute top-2 left-4 rounded-md border border-border bg-popover px-2 py-0.5 text-popover-foreground text-xs">
            {statusLabel}
          </span>
        ) : null}
      </div>
    </section>
  );
}
