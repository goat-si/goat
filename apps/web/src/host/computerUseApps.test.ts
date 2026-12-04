import { describe, expect, it, vi } from "vitest";
import { HostClient } from "./client.ts";
import {
  ComputerUseAppsError,
  isRetryableComputerUseAppsError,
  parseComputerUseApps,
  readComputerUseApps,
  revokeComputerUseApp,
} from "./computerUseApps.ts";
import { HostCapabilityFeed } from "./computerUsePermissions.ts";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import { memoryStorage } from "./outbox.ts";
import type { HostFrame } from "./wire.ts";

describe("computerUseApps wire helpers and HostClient/FakeHost integration", () => {
  it("tracks host_status.computerUseApps on HostCapabilityFeed and resets on close", () => {
    const sent: unknown[] = [];
    const seen: Array<boolean | null> = [];
    const feed = new HostCapabilityFeed((frame) => sent.push(frame), () => "sub-cua-apps");
    feed.onOpen();
    const stop = feed.watch((enabled) => seen.push(enabled), "computerUseApps");
    expect(sent).toEqual([{ type: "subscribe_host_status", subId: "sub-cua-apps" }]);
    feed.onFrame({ type: "host_status", subId: "sub-cua-apps", computerUseApps: true } as HostFrame);
    feed.onFrame({ type: "host_status", subId: "sub-cua-apps" } as HostFrame);
    feed.onClosed();
    expect(seen).toEqual([null, true, false, null]);
    stop();
  });

  it("gates readComputerUseApps and revokeComputerUseApp when capability is disabled", async () => {
    const command = vi.fn();
    expect(await readComputerUseApps(false, "t-1", command)).toBeNull();
    await expect(revokeComputerUseApp(false, "t-1", "Notes", command)).rejects.toThrow(/not available/i);
    expect(command).not.toHaveBeenCalled();
  });

  it("validates ComputerUseApps payloads strictly including threadId scope and uniqueness", () => {
    expect(parseComputerUseApps({ threadId: "t-1", apps: [{ app: "Notes" }, { app: "Safari" }] }, "t-1")).toEqual({
      threadId: "t-1",
      apps: [{ app: "Notes" }, { app: "Safari" }],
    });
    // Cross-thread mismatch rejected
    expect(parseComputerUseApps({ threadId: "t-2", apps: [{ app: "Notes" }] }, "t-1")).toBeNull();
    // Duplicate apps rejected
    expect(parseComputerUseApps({ threadId: "t-1", apps: [{ app: "Notes" }, { app: "Notes" }] }, "t-1")).toBeNull();
    // Blank / untrimmed / control characters rejected
    expect(parseComputerUseApps({ threadId: "t-1", apps: [{ app: " Notes" }] }, "t-1")).toBeNull();
    expect(parseComputerUseApps({ threadId: "t-1", apps: [{ app: "Notes\n" }] }, "t-1")).toBeNull();
    expect(parseComputerUseApps({ threadId: "t-1", apps: [{ app: "" }] }, "t-1")).toBeNull();
    // Missing or null apps rejected
    expect(parseComputerUseApps({ threadId: "t-1", apps: null }, "t-1")).toBeNull();
    expect(parseComputerUseApps(null, "t-1")).toBeNull();
  });

  it("sends exact list_computer_use_apps and revoke_computer_use_app payloads and rejects malformed replies", async () => {
    const errorLog = vi.spyOn(console, "error").mockImplementation(() => {});
    const command = vi
      .fn()
      .mockResolvedValueOnce({
        type: "command_result",
        reqId: "r1",
        ok: true,
        value: { computerUseApps: { threadId: "t-1", apps: [{ app: "Notes" }] } },
      })
      .mockResolvedValueOnce({
        type: "command_result",
        reqId: "r2",
        ok: true,
        value: { computerUseApps: { threadId: "t-1", apps: [] } },
      })
      .mockResolvedValueOnce({
        type: "command_result",
        reqId: "r3",
        ok: true,
        value: { computerUseApps: { threadId: "t-other", apps: [] } },
      });

    const listed = await readComputerUseApps(true, "t-1", command);
    expect(listed).toEqual({ threadId: "t-1", apps: [{ app: "Notes" }] });
    expect(command).toHaveBeenNthCalledWith(1, { type: "list_computer_use_apps", threadId: "t-1" });

    const revoked = await revokeComputerUseApp(true, "t-1", "Notes", command, "req-revoke-1");
    expect(revoked).toEqual({ threadId: "t-1", apps: [] });
    expect(command).toHaveBeenNthCalledWith(
      2,
      { type: "revoke_computer_use_app", threadId: "t-1", app: "Notes" },
      "req-revoke-1",
    );

    await expect(readComputerUseApps(true, "t-1", command)).rejects.toThrow(/Could not load approved apps/i);
    expect(errorLog).toHaveBeenCalledTimes(1);
    errorLog.mockRestore();
  });

  it("integrates with FakeHost and HostClient when enabled and keeps default FakeHost unavailable", async () => {
    const world = demoWorld();
    const threadIds = Object.keys(world.threads);
    const firstThread = threadIds[0]!;
    const secondThread = threadIds[1]!;
    const fake = new FakeHost(world, { runStepMs: 60_000 });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    await new Promise((resolve) => setTimeout(resolve, 0));

    const capabilities: Array<boolean | null> = [];
    const stop = client.watchComputerUseAppsCapability((value) => capabilities.push(value));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(capabilities.at(-1)).toBe(false);

    const unavailable = await client.listComputerUseApps(firstThread);
    expect(unavailable.ok).toBe(false);
    expect(unavailable.error?.reason).toBe("not_available");

    fake.enableComputerUseAppsScene({
      [firstThread]: ["Safari", "Notes"],
      [secondThread]: ["Calendar"],
    });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(capabilities.at(-1)).toBe(true);

    const listed = await readComputerUseApps(true, firstThread, (body, id) => client.command(body, id));
    expect(listed).toEqual({
      threadId: firstThread,
      apps: [{ app: "Notes" }, { app: "Safari" }],
    });

    const afterRevoke = await revokeComputerUseApp(true, firstThread, "Notes", (body, id) => client.command(body, id));
    expect(afterRevoke).toEqual({
      threadId: firstThread,
      apps: [{ app: "Safari" }],
    });

    // Idempotent revoke of an already-absent app still succeeds with current list.
    const repeatRevoke = await revokeComputerUseApp(true, firstThread, "Notes", (body, id) => client.command(body, id));
    expect(repeatRevoke).toEqual({
      threadId: firstThread,
      apps: [{ app: "Safari" }],
    });

    // Unknown thread returns thread_not_found.
    const missing = await client.listComputerUseApps("no-such-thread");
    expect(missing.ok).toBe(false);
    expect(missing.error?.reason).toBe("thread_not_found");

    stop();
    client.close();
  });

  it("classifies 4xx/permission, not_available, and invalid responses as non-retryable and timeout/unavailable/5xx as retryable", async () => {
    const command = vi.fn();
    for (const code of ["permission_denied", "unauthenticated", "invalid_request", "not_found", "conflict", "failed_precondition", "expired", "cancelled"] as const) {
      command.mockResolvedValueOnce({
        type: "command_result",
        reqId: `r-${code}`,
        ok: false,
        error: { code, reason: code, message: "Denied", retryable: false },
      });
      const err = await readComputerUseApps(true, "t-1", command).catch((e: unknown) => e);
      expect(err).toBeInstanceOf(ComputerUseAppsError);
      expect(isRetryableComputerUseAppsError(err)).toBe(false);
    }

    command.mockResolvedValueOnce({
      type: "command_result",
      reqId: "r-not-avail",
      ok: false,
      error: { code: "unavailable", reason: "not_available", message: "Not available", retryable: false },
    });
    const notAvailErr = await readComputerUseApps(true, "t-1", command).catch((e: unknown) => e);
    expect(notAvailErr).toBeInstanceOf(ComputerUseAppsError);
    expect(isRetryableComputerUseAppsError(notAvailErr)).toBe(false);

    for (const code of ["timeout", "unavailable", "internal"] as const) {
      command.mockResolvedValueOnce({
        type: "command_result",
        reqId: `r-${code}`,
        ok: false,
        error: { code, reason: "transient", message: "Transient", retryable: true },
      });
      const err = await readComputerUseApps(true, "t-1", command).catch((e: unknown) => e);
      expect(err).toBeInstanceOf(ComputerUseAppsError);
      expect(isRetryableComputerUseAppsError(err)).toBe(true);
    }

    expect(isRetryableComputerUseAppsError(new Error("network offline"))).toBe(true);
  });
});
