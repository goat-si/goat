// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ProjectServer } from "@goat2/contracts-rs";
import type { CommandResult } from "../host/wire.ts";
import { fakeProjectServer } from "../host/fake-host/projectServersScene.ts";
import {
  LIST_POLL_MS, LOG_POLL_MS, changeProjectServers, createProjectServerLog, readProjectServers, refreshProjectServers, watchProjectServers, type ProjectServersClient,
} from "./projectServersStore.ts";

const reply = (servers: ProjectServer[], logs?: string): CommandResult => ({ type: "command_result", reqId: "r", ok: true, value: { projectServers: { servers, ...(logs === undefined ? {} : { logs }) } } });
const refused = (message: string): CommandResult => ({ type: "command_result", reqId: "r", ok: false, error: { code: "unavailable", reason: "unavailable", message, retryable: true } });
const visible = vi.spyOn(document, "visibilityState", "get");
const showWindow = (state: "visible" | "hidden") => { visible.mockReturnValue(state); document.dispatchEvent(new Event("visibilitychange")); };
const settle = () => vi.advanceTimersByTimeAsync(0);

function host(servers: ProjectServer[]) {
  const state = { servers, logs: "", lists: 0, reads: 0 };
  const client = {
    listProjectServers: vi.fn(async () => { state.lists += 1; return reply(state.servers); }),
    readProjectServerLogs: vi.fn(async () => { state.reads += 1; return reply(state.servers, state.logs); }),
  };
  return { state, client: client as typeof client & ProjectServersClient };
}
const names = (client: object) => readProjectServers(client, "p").servers?.map((server) => server.serverId + ":" + server.status);

beforeEach(() => { vi.useFakeTimers(); visible.mockReturnValue("visible"); });
afterEach(() => { vi.useRealTimers(); });

describe("the list", () => {
  it("is read once for all watchers, again on its interval, and not while the window is hidden or nobody watches", async () => {
    const { client, state } = host([fakeProjectServer("a")]);
    const stops = [watchProjectServers(client, "p", () => {}), watchProjectServers(client, "p", () => {})];
    await settle();
    expect([state.lists, names(client)]).toEqual([1, ["a:running"]]);
    await vi.advanceTimersByTimeAsync(LIST_POLL_MS);
    expect(state.lists).toBe(2);
    showWindow("hidden");
    await vi.advanceTimersByTimeAsync(LIST_POLL_MS * 5);
    expect(state.lists).toBe(2);
    showWindow("visible");
    await settle();
    expect(state.lists).toBe(3);
    for (const stop of stops) stop();
    await vi.advanceTimersByTimeAsync(LIST_POLL_MS * 5);
    expect(state.lists).toBe(3);
  });

  it("does not let a list from before an action undo what the action answered", async () => {
    const { client } = host([]);
    let answerOld: (result: CommandResult) => void = () => {};
    client.listProjectServers.mockImplementationOnce(() => new Promise((resolve) => { answerOld = resolve; }));
    client.listProjectServers.mockImplementation(async () => reply([fakeProjectServer("a", { status: "stopped" })]));
    const reading = refreshProjectServers(client, "p");
    await changeProjectServers(client, "p", async () => reply([fakeProjectServer("a", { status: "stopped" })]));
    expect(names(client)).toEqual(["a:stopped"]);
    answerOld(reply([fakeProjectServer("a")]));
    await reading;
    expect(names(client)).toEqual(["a:stopped"]);
    expect(client.listProjectServers).toHaveBeenCalledTimes(2);
  });

  it("takes a removed server off, and reads again after a failure because some of it may have happened", async () => {
    const { client, state } = host([fakeProjectServer("a"), fakeProjectServer("b")]);
    await refreshProjectServers(client, "p");
    expect(await changeProjectServers(client, "p", async () => reply([]), "a")).toMatchObject({ ok: true });
    expect(names(client)).toEqual(["b:running"]);
    state.servers = [fakeProjectServer("b", { status: "stopped" })];
    expect(await changeProjectServers(client, "p", async () => refused("It did not end."))).toMatchObject({ ok: false, message: "It did not end." });
    await settle();
    expect(names(client)).toEqual(["b:stopped"]);
  });

  it("keeps the known servers when a read fails", async () => {
    const { client } = host([fakeProjectServer("a")]);
    await refreshProjectServers(client, "p");
    client.listProjectServers.mockRejectedValueOnce(new Error("Connection lost"));
    await refreshProjectServers(client, "p");
    expect(readProjectServers(client, "p")).toMatchObject({ servers: [{ serverId: "a" }], error: "Connection lost" });
    await refreshProjectServers(client, "p");
    expect(readProjectServers(client, "p").error).toBeNull();
  });
});

describe("the output", () => {
  it("is read while it is watched and visible, because the host counts a read as use", async () => {
    const { client, state } = host([fakeProjectServer("a")]);
    state.logs = "one\n";
    const log = createProjectServerLog(client, "p", "a");
    const stop = log.subscribe(() => {});
    await settle();
    state.logs = "one\ntwo\n";
    await vi.advanceTimersByTimeAsync(LOG_POLL_MS);
    expect([log.read().text, state.reads]).toEqual(["one\ntwo\n", 2]);
    showWindow("hidden");
    await vi.advanceTimersByTimeAsync(LOG_POLL_MS * 5);
    expect(state.reads).toBe(2);
    showWindow("visible");
    await settle();
    stop();
    await vi.advanceTimersByTimeAsync(LOG_POLL_MS * 5);
    expect(state.reads).toBe(3);
  });

  it("reads an ended server once, and goes on when it runs again", async () => {
    const { client, state } = host([fakeProjectServer("a", { status: "crashed" })]);
    const stop = createProjectServerLog(client, "p", "a").subscribe(() => {});
    await vi.advanceTimersByTimeAsync(LOG_POLL_MS * 5);
    expect(state.reads).toBe(1);
    state.servers = [fakeProjectServer("a")];
    await refreshProjectServers(client, "p");
    await vi.advanceTimersByTimeAsync(LOG_POLL_MS);
    expect(state.reads).toBe(2);
    stop();
  });
});
