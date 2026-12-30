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

// The host checks idle under its admission lock. Explicit restarts of a background host
// skip the server's version check, so the caller must check replacement order.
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

// Explicit stop can interrupt active work. An unattended stop still respects an install in progress.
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

// The host checks ownership under the detach lock. A lost reply leaves the decision to the host via stdin.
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
