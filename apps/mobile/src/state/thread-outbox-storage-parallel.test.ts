import { expect, it, vi } from "vite-plus/test";

const reads = vi.hoisted(() => {
  let releaseFirst = () => {};
  let firstStarted = () => {};
  return {
    started: new Promise<void>((resolve) => {
      firstStarted = resolve;
    }),
    blocked: new Promise<void>((resolve) => {
      releaseFirst = resolve;
    }),
    start: () => firstStarted(),
    release: () => releaseFirst(),
    names: [] as string[],
  };
});

vi.mock("expo-file-system", () => {
  class File {
    constructor(readonly name: string) {}
    async text() {
      reads.names.push(this.name);
      if (this.name === "first.json") {
        reads.start();
        await reads.blocked;
      }
      return "{";
    }
  }
  class Directory {
    create() {}
    list() {
      return [new File("first.json"), new File("second.json")];
    }
  }
  return { File, Directory, Paths: { document: "/documents" } };
});

it("starts independent outbox reads together and preserves error order", async () => {
  const { expoThreadOutboxStorage } = await import("./thread-outbox-storage");
  const loading = expoThreadOutboxStorage.load();
  await reads.started;
  try {
    expect(reads.names).toEqual(["first.json", "second.json"]);
  } finally {
    reads.release();
  }
  const result = await loading;
  expect(result.messages).toEqual([]);
  expect(result.errors.map((error) => error.fileName)).toEqual(["first.json", "second.json"]);
});
