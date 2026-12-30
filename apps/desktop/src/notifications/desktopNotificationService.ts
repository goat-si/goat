// Main retains notifications across renderer reloads because garbage collection drops pending clicks.

export interface DesktopNotificationRequest {
  readonly id: string;
  readonly title: string;
  readonly body?: string;
  readonly silent?: boolean;
  readonly requireInteraction?: boolean;
  readonly threadId: string;
  /** A needs-you banner (closed when its thread has no open ask); else a reply/completion banner (closed on read). */
  readonly ask?: boolean;
}

export interface DesktopNotificationLike {
  show(): void;
  close(): void;
  on(event: "click", listener: () => void): unknown;
  on(event: "close", listener: (details?: { readonly reason?: string }) => void): unknown;
  on(event: "failed", listener: () => void): unknown;
}

export interface DesktopNotificationDeps {
  readonly platform: NodeJS.Platform;
  readonly create: (request: DesktopNotificationRequest) => DesktopNotificationLike;
  readonly onClick: (request: DesktopNotificationRequest, ownerId: number) => void;
  readonly log?: (message: string) => void;
}

export const MAX_RETAINED_NOTIFICATIONS = 64;

// Some Linux notification servers require an icon file. The tarball has no installed theme icon.
export function electronNotificationOptions(
  request: DesktopNotificationRequest,
  platform: NodeJS.Platform,
  linuxIcon: string | undefined,
) {
  return {
    id: request.id,
    title: request.title,
    body: request.body ?? "",
    silent: request.silent ?? false,
    timeoutType: request.requireInteraction ? ("never" as const) : ("default" as const),
    ...(platform === "linux" && linuxIcon !== undefined ? { icon: linuxIcon } : {}),
  };
}

interface Retained {
  readonly request: DesktopNotificationRequest;
  readonly notification: DesktopNotificationLike;
  readonly ownerId: number;
}

export function createDesktopNotificationService(deps: DesktopNotificationDeps) {
  const retained = new Map<string, Retained>();
  const drop = (id: string, entry: Retained) => {
    if (retained.get(id) === entry) retained.delete(id);
  };
  const closeEntry = (id: string) => {
    const entry = retained.get(id);
    if (!entry) return;
    retained.delete(id);
    try {
      entry.notification.close();
    } catch (error) {
      deps.log?.(`notification not closed: ${String(error)}`);
    }
  };
  return {
    show(request: DesktopNotificationRequest, ownerId: number): boolean {
      const current = retained.get(request.id);
      // macOS redraw guard: re-posting the same identifier redraws (and re-animates) a banner that is still up.
      if (
        current &&
        current.request.title === request.title &&
        current.request.body === request.body &&
        current.request.silent === request.silent &&
        current.request.threadId === request.threadId
      ) {
        return true;
      }
      if (current) closeEntry(request.id);
      let notification: DesktopNotificationLike;
      try {
        notification = deps.create(request);
      } catch (error) {
        deps.log?.(`notification not created: ${String(error)}`);
        return false;
      }
      const entry: Retained = { request, notification, ownerId };
      notification.on("click", () => {
        drop(request.id, entry);
        deps.onClick(request, entry.ownerId);
      });
      notification.on("close", (details) => {
        // Windows: a toast that timed out moved into Action Center and is still clickable; keep it until it is
        // clicked, dismissed by the host or replaced.
        if (deps.platform === "win32" && details?.reason === "timedOut") return;
        drop(request.id, entry);
      });
      notification.on("failed", () => drop(request.id, entry));
      retained.set(request.id, entry);
      while (retained.size > MAX_RETAINED_NOTIFICATIONS) {
        const oldest = retained.keys().next().value;
        if (oldest === undefined) break;
        closeEntry(oldest);
      }
      try {
        notification.show();
      } catch (error) {
        drop(request.id, entry);
        deps.log?.(`notification not shown: ${String(error)}`);
        return false;
      }
      return true;
    },
    close(id: string): void {
      closeEntry(id);
    },
    dismiss(threadId: string, kind: "ask" | "other"): number {
      let closed = 0;
      for (const [id, entry] of [...retained]) {
        if (entry.request.threadId !== threadId || (entry.request.ask === true) !== (kind === "ask")) continue;
        closeEntry(id);
        closed++;
      }
      return closed;
    },
    size: () => retained.size,
  };
}
