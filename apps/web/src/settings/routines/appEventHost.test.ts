import { describe, expect, it, vi } from "vitest";
import type { HostClient } from "../../host/client.ts";
import { listAppEventAttempts, listAppEventCatalog, testAppEventTask } from "./appEventHost.ts";

function client(value: unknown, connection = "open"): HostClient {
  return { getSnapshot: () => ({ connection }), command: vi.fn().mockResolvedValue(value) } as unknown as HostClient;
}

describe("app event host commands", () => {
  it("sends the catalog, attempt list, and test frames", async () => {
    const host = client({ ok: true, value: { appEventCatalog: [], appEventAttempts: [], appEventAttempt: { id: "a" } } });
    expect(await listAppEventCatalog(host)).toEqual({ ok: true, value: [] });
    expect(await listAppEventAttempts(host, "task")).toEqual({ ok: true, value: [] });
    expect(await testAppEventTask(host, "task", "hello")).toEqual({ ok: true, value: { id: "a" } });
    expect(host.command).toHaveBeenNthCalledWith(1, { type: "list_app_event_catalog" });
    expect(host.command).toHaveBeenNthCalledWith(2, { type: "list_app_event_attempts", scheduledTaskId: "task" });
    expect(host.command).toHaveBeenNthCalledWith(3, { type: "test_app_event_task", scheduledTaskId: "task", text: "hello" });
  });
  it("offers only instant connections from the catalog", async () => {
    const push = { provider: "github", connectionId: "gh-1", label: "GitHub webhook", eventTypes: ["push"], transport: "push", available: true };
    const poll = { ...push, connectionId: "github:github.com", transport: "poll" };
    expect(await listAppEventCatalog(client({ ok: true, value: { appEventCatalog: [push, poll] } }))).toEqual({ ok: true, value: [push] });
  });
  it("reports disconnected, unsupported, malformed and host failures", async () => {
    expect(await listAppEventCatalog(null)).toEqual({ ok: false, kind: "disconnected" });
    expect(await listAppEventCatalog(client({}, "closed"))).toEqual({ ok: false, kind: "disconnected" });
    expect(await listAppEventCatalog(client({ ok: false, error: { code: "bad_frame" } }))).toEqual({ ok: false, kind: "unavailable" });
    expect(await listAppEventCatalog(client({ ok: true, value: {} }))).toEqual({ ok: false, kind: "unavailable" });
    expect(await listAppEventCatalog(client({ ok: false, error: { code: "invalid_request", message: "bad request" } }))).toEqual({ ok: false, kind: "error", message: "bad request" });
  });
});
