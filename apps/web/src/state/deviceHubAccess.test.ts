// @vitest-environment jsdom
import { EnvironmentId } from "@goat2/contracts";
import { AsyncResult, AtomRegistry } from "effect/reactivity";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { deviceHubAccessAtom } from "./device.ts";

describe("deviceHubAccessAtom", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    (window as { goat2Host?: unknown }).goat2Host = {
      getHostEndpoint: () => ({ wsUrl: "ws://127.0.0.1:43876/ws", token: "host-token", status: "ready" }),
      onHostEndpointChanged: () => () => {},
    };
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
    delete (window as { goat2Host?: unknown }).goat2Host;
  });

  it("asks for a ticket again, slower each time, until the host gives one", async () => {
    const startedAt = Date.now();
    const askedAt: number[] = [];
    let answers = false;
    vi.stubGlobal("fetch", async () => {
      askedAt.push((Date.now() - startedAt) / 1_000);
      return answers ? Response.json({ ticket: "fresh" }) : new Response("too many tickets", { status: 429 });
    });
    const registry = AtomRegistry.make();
    const atom = deviceHubAccessAtom(EnvironmentId.make("hub-access-retry"));
    const unsubscribe = registry.subscribe(atom, () => {});
    registry.get(atom);
    await vi.advanceTimersByTimeAsync(92_000);
    expect(askedAt).toEqual([0, 1, 3, 7, 15, 31, 61, 91]);
    expect(AsyncResult.isSuccess(registry.get(atom))).toBe(false);

    answers = true;
    await vi.advanceTimersByTimeAsync(30_000);
    const result = registry.get(atom);
    expect(AsyncResult.isSuccess(result) && result.value.query).toEqual({ wsTicket: "fresh" });
    const asked = askedAt.length;
    await vi.advanceTimersByTimeAsync(120_000);
    expect(askedAt).toHaveLength(asked);
    unsubscribe();
  });

  it("stops asking when no view needs the ticket", async () => {
    const fetchMock = vi.fn(async () => new Response("down", { status: 503 }));
    vi.stubGlobal("fetch", fetchMock);
    const registry = AtomRegistry.make();
    const atom = deviceHubAccessAtom(EnvironmentId.make("hub-access-unmounted"));
    const unsubscribe = registry.subscribe(atom, () => {});
    registry.get(atom);
    await vi.advanceTimersByTimeAsync(3_500);
    unsubscribe();
    registry.dispose();
    const asked = fetchMock.mock.calls.length;
    await vi.advanceTimersByTimeAsync(120_000);
    expect(fetchMock).toHaveBeenCalledTimes(asked);
  });
});
