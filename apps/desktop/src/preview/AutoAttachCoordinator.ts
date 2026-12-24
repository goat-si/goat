// One owner of Target.setAutoAttach per guest debugger. Observation (automation/OopifRouting.ts), screenshots
// (CaptureRedaction.ts) and recordings (RecordingRedaction.ts) all need the flattened sessions of cross-process iframes,
// and Chromium has one auto-attach switch per debugger client: whoever turned it off used to detach the sessions the
// others still relied on. Each of them now holds a lease here instead:
// - auto-attach stays on and every iframe session stays attached while any lease is held; the last release detaches
//   the sessions and turns it off,
// - new frames attach paused (waitForDebuggerOnStart) while any lease asks for it (a recording), running otherwise,
// - Chromium reports a target only once, so a lease taken later reads the sessions already attached from targets(),
// - a lease that no longer wants a session (observation drops sign-in and payment frames) detaches it at once, or, while
//   another lease may still use it, when that lease is released.
// No lock: every command a state change needs is sent in the same turn as the change, and Chromium runs a debugger's
// commands in the order they were sent, so an enable that follows a release is never undone by it.
import { buildWorkletSafeAutoAttach } from "./cdpAutoAttach.ts";

type MessageListener = (event: unknown, method: string, params: unknown, sessionId?: string) => void;

export interface AutoAttachDebuggee {
  sendCommand(method: string, params?: Record<string, unknown>, sessionId?: string): Promise<unknown>;
  on(event: "message", listener: MessageListener): unknown;
  off(event: "message", listener: MessageListener): unknown;
}

export interface AttachedFrameTarget {
  readonly sessionId: string;
  readonly targetId: string;
  readonly url: string;
  readonly parentFrameId: string | undefined;
  readonly parentSessionId: string | undefined;
}

export interface AutoAttachLeaseOptions {
  /** New frames wait for Runtime.runIfWaitingForDebugger; the holder must resume each one. */
  readonly paused?: boolean;
  /** Sends this lease's commands (a holder with its own deadlines); default: the debugger itself. */
  readonly send?: (method: string, params: Record<string, unknown>, sessionId: string | undefined) => Promise<unknown>;
  /** A frame attached, or its address changed. Told once the event was handled, so it may drop the session. */
  readonly onTarget?: (target: AttachedFrameTarget) => void;
  /** A session ended (detached, its frame removed or its parent session gone). */
  readonly onSessionGone?: (sessionId: string) => void;
  /** The debugger detached: the lease, auto-attach and every session are gone. */
  readonly onLost?: () => void;
}

export interface AutoAttachLease {
  /** False after release() and after the debugger detached. */
  readonly active: () => boolean;
  /** Turns auto-attach on for the tab's own session (undefined) or a child session. Repeating it is harmless. */
  readonly enable: (sessionId?: string) => Promise<void>;
  /** True once an enable of this session was answered and nothing tore it down since. */
  readonly isEnabled: (sessionId?: string) => boolean;
  /** The attached cross-process iframes, parents before their children. */
  readonly targets: () => ReadonlyArray<AttachedFrameTarget>;
  readonly dropSession: (sessionId: string) => void;
  /** Idempotent. Rejects when the last release could not turn auto-attach off. */
  readonly release: () => Promise<void>;
}

export interface AutoAttachCoordinator {
  readonly acquire: (options?: AutoAttachLeaseOptions) => AutoAttachLease;
  readonly holders: () => number;
  /** The debugger detached (ControlSession.ts): forgets everything and sends nothing. */
  readonly reset: () => void;
}

interface Holder {
  readonly options: AutoAttachLeaseOptions;
  readonly send: NonNullable<AutoAttachLeaseOptions["send"]>;
}

const createAutoAttachCoordinator = (debuggee: AutoAttachDebuggee): AutoAttachCoordinator => {
  const holders = new Set<Holder>();
  const attached = new Map<string, AttachedFrameTarget>();
  /** Sessions auto-attach was turned on for ("" is the tab's own): the mode sent, and whether it was answered. */
  const enabled = new Map<string, { readonly paused: boolean; answered: boolean }>();
  /** Sessions a holder dropped while another one may still use them. */
  const unwanted = new Map<string, Holder>();
  const wantsPaused = () => [...holders].some((holder) => holder.options.paused === true);

  const forgetSession = (sessionId: string): void => {
    enabled.delete(sessionId);
    unwanted.delete(sessionId);
    const known = attached.delete(sessionId);
    // Chromium reports nothing for the sessions below one that ended.
    for (const child of [...attached.values()]) if (child.parentSessionId === sessionId) forgetSession(child.sessionId);
    if (known) for (const holder of [...holders]) holder.options.onSessionGone?.(sessionId);
  };

  const resume = (sessionId: string): void => {
    // Not through a holder: a screenshot does not send to a session that missed one of its deadlines.
    void debuggee.sendCommand("Runtime.runIfWaitingForDebugger", {}, sessionId).catch(() => undefined);
  };

  /** After the event was handled: Chromium crashes when a session is detached from inside the event that reports it. */
  const announce = (sessionId: string): void => {
    setImmediate(() => {
      for (const holder of [...holders]) {
        const target = attached.get(sessionId);
        if (target) holder.options.onTarget?.(target);
      }
    });
  };

  const onMessage: MessageListener = (_event, method, params, rawSessionId) => {
    const value = (params ?? {}) as {
      sessionId?: unknown;
      waitingForDebugger?: unknown;
      targetInfo?: { targetId?: unknown; type?: unknown; url?: unknown; parentFrameId?: unknown };
    };
    const info = value.targetInfo;
    if (method === "Target.attachedToTarget") {
      if (typeof value.sessionId !== "string" || info?.type !== "iframe" || typeof info.targetId !== "string") return;
      attached.set(value.sessionId, {
        sessionId: value.sessionId,
        targetId: info.targetId,
        url: typeof info.url === "string" ? info.url : "",
        parentFrameId: typeof info.parentFrameId === "string" ? info.parentFrameId : undefined,
        // Electron reports the tab's own session as "".
        parentSessionId: rawSessionId ? rawSessionId : undefined,
      });
      // Attached for a holder that has gone since: nobody else would let the frame run.
      if (value.waitingForDebugger === true && !wantsPaused()) resume(value.sessionId);
      announce(value.sessionId);
    } else if (method === "Target.detachedFromTarget") {
      if (typeof value.sessionId === "string") forgetSession(value.sessionId);
    } else if (method === "Target.targetInfoChanged") {
      for (const [sessionId, target] of [...attached]) {
        if (target.targetId !== info?.targetId) continue;
        attached.set(sessionId, {
          ...target,
          ...(typeof info.url === "string" ? { url: info.url } : {}),
          ...(typeof info.parentFrameId === "string" ? { parentFrameId: info.parentFrameId } : {}),
        });
        announce(sessionId);
      }
    }
  };

  const setMode = async (holder: Holder, key: string, paused: boolean): Promise<void> => {
    const state = { paused, answered: false };
    // Recorded before the answer: a command that never answers may still have been applied and must be undone.
    enabled.set(key, state);
    await holder.send("Target.setAutoAttach", buildWorkletSafeAutoAttach(paused), key === "" ? undefined : key);
    state.answered = true;
  };

  const detachSession = (holder: Holder, sessionId: string): void => {
    const parentSessionId = attached.get(sessionId)?.parentSessionId;
    forgetSession(sessionId);
    void holder.send("Target.detachFromTarget", { sessionId }, parentSessionId).catch(() => undefined);
  };

  const releaseHolder = async (holder: Holder): Promise<void> => {
    if (!holders.delete(holder)) return;
    for (const [sessionId, requester] of [...unwanted]) {
      if (requester === holder) unwanted.delete(sessionId);
      else if (holders.size === 1 && holders.has(requester)) detachSession(requester, sessionId);
    }
    const [remaining] = holders;
    if (remaining !== undefined) {
      if (holder.options.paused === true && !wantsPaused()) {
        for (const [key, state] of [...enabled]) if (state.paused) void setMode(remaining, key, false).catch(() => undefined);
        // A frame that attached while the holder was finishing may still wait for it.
        for (const sessionId of attached.keys()) resume(sessionId);
      }
      return;
    }
    const wasEnabled = enabled.has("");
    const sessions = [...attached.values()].reverse();
    attached.clear();
    enabled.clear();
    unwanted.clear();
    debuggee.off("message", onMessage);
    const detaching = sessions.map((target) =>
      holder.send("Target.detachFromTarget", { sessionId: target.sessionId }, target.parentSessionId).catch(() => undefined),
    );
    const disabling = wasEnabled
      ? holder.send("Target.setAutoAttach", { autoAttach: false, waitForDebuggerOnStart: false, flatten: true }, undefined)
      : Promise.resolve();
    await Promise.all([disabling, ...detaching]);
  };

  return {
    acquire: (options = {}) => {
      const holder: Holder = {
        options,
        send:
          options.send ??
          (async (method, params, sessionId) =>
            sessionId === undefined ? debuggee.sendCommand(method, params) : debuggee.sendCommand(method, params, sessionId)),
      };
      if (holders.size === 0) debuggee.on("message", onMessage);
      holders.add(holder);
      const active = () => holders.has(holder);
      return {
        active,
        enable: async (sessionId) => {
          if (!active()) throw new Error("the auto-attach lease ended");
          await setMode(holder, sessionId ?? "", wantsPaused());
        },
        isEnabled: (sessionId) => {
          const state = active() ? enabled.get(sessionId ?? "") : undefined;
          return state !== undefined && state.answered && state.paused === wantsPaused();
        },
        targets: () => (active() ? [...attached.values()] : []),
        dropSession: (sessionId) => {
          if (!active()) return;
          if (holders.size > 1) unwanted.set(sessionId, holder);
          else detachSession(holder, sessionId);
        },
        release: () => releaseHolder(holder),
      };
    },
    holders: () => holders.size,
    reset: () => {
      if (holders.size === 0) return;
      const lost = [...holders];
      holders.clear();
      attached.clear();
      enabled.clear();
      unwanted.clear();
      try {
        debuggee.off("message", onMessage);
      } catch {
        // The guest is destroyed and its debugger with it.
      }
      for (const holder of lost) holder.options.onLost?.();
    },
  };
};

const coordinators = new WeakMap<object, AutoAttachCoordinator>();

/** The debugger's coordinator (BrowserControlSession.autoAttach), for holders that are handed the debugger alone. */
export const autoAttachCoordinatorFor = (debuggee: AutoAttachDebuggee): AutoAttachCoordinator => {
  let coordinator = coordinators.get(debuggee);
  if (!coordinator) coordinators.set(debuggee, (coordinator = createAutoAttachCoordinator(debuggee)));
  return coordinator;
};
