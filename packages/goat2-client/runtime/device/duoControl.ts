export type DuoPose = "closed" | "book" | "open" | "laptop" | "tent";
export type DuoOrientation =
  | "portrait"
  | "landscape_left"
  | "portrait_upside_down"
  | "landscape_right";
export type DuoCommand =
  | { control: "angle"; value: number }
  | { control: "pose"; value: DuoPose }
  | { control: "table"; value: boolean }
  | { control: "physical"; value: "faceup" | "facedown" }
  | { control: "orientation"; value: DuoOrientation };
export type DuoControlState = {
  pending: boolean;
  requested: DuoCommand | null;
  error: string | null;
};

/** The fold fields of a device stream's screen. */
export interface DuoScreen {
  readonly orientation: DuoOrientation;
  readonly screenId?: number;
  readonly hingeAngle?: number;
  readonly hingePose?: DuoPose | null;
}

/** The platform's timers, which the stream that owns the control queue passes in. */
export interface DuoTimers<Handle> {
  readonly setTimeout: (callback: () => void, ms: number) => Handle;
  readonly clearTimeout: (handle: Handle) => void;
}

/**
 * A fold across the closed position hands off in steps, and the outgoing display first reports
 * the incoming one's orientation, so an unsettled screen's orientation does not say how the
 * phone is held. Stands such as Tent can also rest unsettled on the cover.
 */
export function duoScreenSettled(screen: Pick<DuoScreen, "screenId" | "hingeAngle">) {
  const angle = screen.hingeAngle ?? (screen.screenId === 1 ? 0 : 180);
  return (screen.screenId === 1) === (angle === 0);
}

/**
 * The inner panel is mounted a quarter turn from the cover, so its landscape
 * orientation means a vertical phone.
 */
export function duoFoldState(screen: DuoScreen) {
  const angle = screen.hingeAngle ?? (screen.screenId === 1 ? 0 : 180);
  const landscape = screen.orientation.startsWith("landscape");
  return {
    fold: angle === 0 ? "closed" : angle === 180 ? "open" : "half",
    stand: screen.hingePose === "laptop" || screen.hingePose === "tent",
    phoneVertical: screen.screenId === 1 ? !landscape : landscape,
    settled: duoScreenSettled(screen),
  } as const;
}

export function duoHoldOrientation(
  vertical: boolean,
  screenId: number | undefined,
): DuoOrientation {
  if (screenId === 1) return vertical ? "portrait" : "landscape_left";
  return vertical ? "landscape_left" : "portrait_upside_down";
}

export function createDuoControl<Handle>(options: {
  timers: DuoTimers<Handle>;
  send: (request: { requestId: number; command: DuoCommand }) => boolean;
  onChange: (state: DuoControlState) => void;
  timeoutMs?: number;
}) {
  let nextId = 1;
  let active: { requestId: number; command: DuoCommand } | null = null;
  let queued: DuoCommand | null = null;
  let timer: Handle | null = null;
  const publish = (error: string | null = null) =>
    options.onChange({ pending: !!active, requested: queued ?? active?.command ?? null, error });
  const clear = (error: string | null = null) => {
    if (timer !== null) options.timers.clearTimeout(timer);
    timer = null;
    active = null;
    queued = null;
    publish(error);
  };
  const drain = () => {
    if (active || !queued) return;
    active = { requestId: nextId++, command: queued };
    queued = null;
    const id = active.requestId;
    timer = options.timers.setTimeout(() => {
      if (active?.requestId === id) clear("Device control timed out. Its position is unknown.");
    }, options.timeoutMs ?? 5_000);
    publish();
    if (!options.send(active)) clear("Device is disconnected.");
  };
  return {
    enqueue(command: DuoCommand) {
      if (
        command.control === "angle" &&
        (!Number.isFinite(command.value) || command.value < 0 || command.value > 180)
      )
        return;
      queued = command;
      if (active) publish();
      else drain();
    },
    receive(reply: { requestId: number; ok: boolean; error?: string }) {
      if (!active || reply.requestId !== active.requestId) return;
      if (timer !== null) options.timers.clearTimeout(timer);
      timer = null;
      active = null;
      if (!reply.ok) {
        clear(reply.error ?? "Device control failed. Its position is unknown.");
        return;
      }
      if (queued) drain();
      else publish();
    },
    clear,
  };
}

export function createDuoPinch(options: {
  angle: () => number;
  contains: (x: number, y: number) => boolean;
  change: (angle: number | null) => void;
}) {
  let angle: number | null = null;
  return {
    begin(x: number, y: number) {
      if (!options.contains(x, y)) return false;
      angle = Math.max(0, Math.min(180, options.angle()));
      return true;
    },
    move(logScale: number) {
      if (angle === null || !Number.isFinite(logScale)) return;
      const next = Math.max(0, Math.min(180, angle + logScale * 120));
      if (next === angle) return;
      angle = next;
      options.change(next);
    },
    end() {
      if (angle === null) return;
      angle = null;
      options.change(null);
    },
    get active() {
      return angle !== null;
    },
  };
}
