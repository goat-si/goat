import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("../../native/lazyNativeModules", () => ({ loadFileSystem: async () => ({}) }));

import {
  goatBotOutboxFileName,
  makeGoatBotOutboxStore,
  type GoatBotOutboxFiles,
  type MobileGoatBotOutboxRecord,
} from "./goatBotOutboxStore";

const environmentId = EnvironmentId.make("env-1");
const bot = { environmentId, threadId: ThreadId.make("bot") };
const record = (clientKey: string, status: MobileGoatBotOutboxRecord["status"] = "waiting") =>
  ({ clientKey, text: clientKey, attachments: [], createdAt: "2026-12-13T00:00:00Z", bot, status }) as const;

function memoryFiles() {
  const files = new Map<string, string>();
  const gates: Array<() => void> = [];
  let hold = false;
  const api: GoatBotOutboxFiles = {
    read: async (name) => files.get(name) ?? null,
    write: async (name, contents) => {
      if (hold) await new Promise<void>((resolve) => gates.push(resolve));
      files.set(name, contents);
    },
    remove: async (name) => {
      files.delete(name);
    },
    setAside: async (name) => {
      const contents = files.get(name);
      files.delete(name);
      if (contents !== undefined) files.set(`${name}.unreadable`, contents);
    },
  };
  return {
    api,
    files,
    holdWrites: () => {
      hold = true;
    },
    releaseWrites: () => {
      hold = false;
      for (const gate of gates.splice(0)) gate();
    },
  };
}

describe("GOAT Bot outbox store (Part 7-02, H-36)", () => {
  it("keeps unsent messages across a restart and removes the file once none is left", async () => {
    const memory = memoryFiles();
    const store = makeGoatBotOutboxStore(memory.api);
    await store.save(environmentId, [record("a"), record("b", "failed")]);
    const reopened = makeGoatBotOutboxStore(memory.api);
    expect((await reopened.load(environmentId)).map((entry) => [entry.clientKey, entry.status])).toEqual([
      ["a", "waiting"],
      ["b", "failed"],
    ]);
    await reopened.save(environmentId, []);
    expect(memory.files.has(goatBotOutboxFileName(environmentId))).toBe(false);
  });

  it("sets an unreadable file aside instead of overwriting it", async () => {
    const memory = memoryFiles();
    memory.files.set(goatBotOutboxFileName(environmentId), "{not json");
    const warn = vi.fn();
    const store = makeGoatBotOutboxStore(memory.api, warn);
    expect(await store.load(environmentId)).toEqual([]);
    expect(memory.files.get(`${goatBotOutboxFileName(environmentId)}.unreadable`)).toBe("{not json");
    expect(warn).toHaveBeenCalledOnce();
  });

  it("rejects when the file cannot be read, so the caller writes nothing over it", async () => {
    const memory = memoryFiles();
    const store = makeGoatBotOutboxStore({
      ...memory.api,
      read: async () => {
        throw new Error("locked");
      },
    });
    await expect(store.load(environmentId)).rejects.toThrow("locked");
  });

  it("settles each save only after a write that holds its list, newest last", async () => {
    const memory = memoryFiles();
    const store = makeGoatBotOutboxStore(memory.api);
    memory.holdWrites();
    const first = store.save(environmentId, [record("a")]);
    const second = store.save(environmentId, [record("a"), record("b")]);
    let secondDone = false;
    void second.then(() => {
      secondDone = true;
    });
    memory.releaseWrites();
    await first;
    await second;
    expect(secondDone).toBe(true);
    expect((await store.load(environmentId)).map((entry) => entry.clientKey)).toEqual(["a", "b"]);
  });

  it("deletes a removed computer's file and drops a save still pending from before", async () => {
    const memory = memoryFiles();
    const store = makeGoatBotOutboxStore(memory.api);
    await store.save(environmentId, [record("a")]);
    memory.holdWrites();
    const running = store.save(environmentId, [record("a"), record("b")]);
    const late = store.save(environmentId, [record("a"), record("b"), record("c")]);
    const cleared = store.clear(environmentId);
    memory.releaseWrites();
    await Promise.allSettled([running, late]);
    await cleared;
    expect(memory.files.has(goatBotOutboxFileName(environmentId))).toBe(false);
    expect(await store.load(environmentId)).toEqual([]);
  });
});

it("retains the exact elected owner and decimal counters over a restart", async () => {
  const { api } = memoryFiles();
  const expectedPoolOwner = { clusterId: "c", nodeId: "env-1", generation: "9007199254740993", rosterRevision: "2" };
  const message = { ...record("fenced"), expectedPoolOwner };
  await makeGoatBotOutboxStore(api).save(environmentId, [message]);
  expect(await makeGoatBotOutboxStore(api).load(environmentId)).toEqual([message]);
});
