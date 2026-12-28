import type { HostRecord } from "./hostAttach.ts";

/** The caller rechecks process identity after the read. An absent answer remains unknown. */
export async function readBusyThreads(
  port: number, token: string, timeoutMs: number,
): Promise<{ readonly busyThreads: number } | null> {
  try {
    const response = await fetch(`http://127.0.0.1:${port}/lifecycle`, {
      headers: { authorization: `Bearer ${token}` },
      signal: AbortSignal.timeout(timeoutMs),
    });
    if (response.status !== 200) {
      await response.body?.cancel();
      return null;
    }
    const body = await response.json() as { busyThreads?: unknown };
    const count = body.busyThreads;
    return typeof count === "number" && Number.isSafeInteger(count) && count >= 0 ? { busyThreads: count } : null;
  } catch {
    return null;
  }
}

/** New hosts admit a stop only for the same instance and a monotonic bundled replacement.
 * The server's admission fence decides idle, including work started since the last UI poll.
 * A host kept running in the background takes only the explicit form, as `goat2 host restart` sends it: same instance and
 * same idle fence. It does not compare versions, so the caller has (updateReplacement, canReplaceHost). */
export async function stopForReplacement(record: HostRecord, bundled: string): Promise<{ status: number; busy: number }> {
  try {
    const response = await fetch(`http://127.0.0.1:${record.port}/lifecycle/stop-if-idle`, {
      method: "POST",
      headers: {
        authorization: `Bearer ${record.token}`,
        "x-goat-host-instance": record.instance,
        "x-goat-replacement-version": bundled,
        ...(record.owner === "service" ? { "x-goat-explicit-stop": "1" } : {}),
      },
      signal: AbortSignal.timeout(3_000),
    });
    if (response.status === 409) {
      const body = await response.json().catch(() => ({})) as { busyThreads?: unknown };
      return { status: response.status, busy: typeof body.busyThreads === "number" ? body.busyThreads : 0 };
    }
    await response.body?.cancel().catch(() => undefined);
    return { status: response.status, busy: 0 };
  } catch {
    return { status: 0, busy: 0 };
  }
}

/** The explicit stop, accepted in every state, also with work running and after a release for an update. The caller
 * has proven the host is this app's and the person agreed to stop its work. Unattended, a host that installs something
 * refuses with 409. The status, 0 without an answer. */
export async function stopNow(record: HostRecord, unattended = false): Promise<number> {
  try {
    const response = await fetch(`http://127.0.0.1:${record.port}/lifecycle/stop`, {
      method: "POST",
      headers: { authorization: `Bearer ${record.token}`, ...(unattended ? { "x-goat-unattended": "1" } : {}) },
      signal: AbortSignal.timeout(3_000),
    });
    await response.body?.cancel().catch(() => undefined);
    return response.status;
  } catch {
    return 0;
  }
}

/** Whether the host has accepted a stop; null without an answer. */
export async function readStopping(record: HostRecord): Promise<boolean | null> {
  try {
    const response = await fetch(`http://127.0.0.1:${record.port}/lifecycle`, {
      headers: { authorization: `Bearer ${record.token}` },
      signal: AbortSignal.timeout(1_000),
    });
    const body = await response.json() as { stopping?: unknown };
    return response.status === 200 ? body.stopping === true : null;
  } catch {
    return null;
  }
}

/**
 * Asks the host this app spawned to stop if it is still app-owned, at the port and with the
 * token of the record it published; the host decides against a detach under one lock
 * (lifecycle.rs). "stopping": accepted, it shuts itself down; "detached": refused, it is not ours
 * to end; "unreachable": no answer (the caller lets the host decide through its stdin).
 */
export async function askHostToStop(record: HostRecord): Promise<"stopping" | "detached" | "unreachable"> {
  if (record.token === null) return "unreachable";
  let status: number | null = null;
  try {
    const response = await fetch(`http://127.0.0.1:${record.port}/lifecycle/stop-if-owned`, {
      method: "POST",
      headers: { authorization: `Bearer ${record.token}` },
      signal: AbortSignal.timeout(1_500),
    });
    status = response.status;
    await response.body?.cancel().catch(() => undefined);
  } catch {
    // No answer (or the reply was lost).
  }
  if (status === 200) return "stopping";
  if (status === 409) return "detached";
  return "unreachable";
}
