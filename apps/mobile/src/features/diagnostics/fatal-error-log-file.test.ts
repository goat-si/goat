import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

const files = vi.hoisted(() => new Map<string, string>());

// expo-file-system 58: write() is an AsyncFunction (resolves later), writeSync() writes before returning.
vi.mock("expo-file-system", () => {
  class File {
    readonly uri: string;
    constructor(...parts: ReadonlyArray<string | { readonly uri: string }>) {
      this.uri = parts.map((part) => (typeof part === "string" ? part : part.uri)).join("/");
    }
    get exists() {
      return files.has(this.uri);
    }
    textSync() {
      return files.get(this.uri) ?? "";
    }
    write(text: string) {
      return new Promise<void>((resolve) =>
        setTimeout(() => {
          files.set(this.uri, text);
          resolve();
        }, 0),
      );
    }
    writeSync(text: string) {
      files.set(this.uri, text);
    }
    delete() {
      files.delete(this.uri);
    }
  }
  return { File, Paths: { cache: { uri: "cache" }, document: { uri: "documents" } } };
});

type Handler = (error: unknown, isFatal?: boolean) => void;
let handler: Handler;
const onDisk: Array<string | undefined> = [];

beforeEach(() => {
  files.clear();
  onDisk.length = 0;
  handler = () => {
    onDisk.push([...files.values()][0]);
  };
  (globalThis as { ErrorUtils?: unknown }).ErrorUtils = {
    getGlobalHandler: () => handler,
    setGlobalHandler: (next: Handler) => {
      handler = next;
    },
  };
});

afterEach(() => {
  delete (globalThis as { ErrorUtils?: unknown }).ErrorUtils;
});

it("has the fatal error on disk before the replaced handler aborts the app", async () => {
  const { installAppFatalErrorRecorder } = await import("./fatal-error-log-file");
  installAppFatalErrorRecorder();

  handler(new TypeError("Cannot read property 'uri' of undefined"), true);

  expect(onDisk).toHaveLength(1);
  expect(onDisk[0]).toContain("TypeError: Cannot read property 'uri' of undefined");
});

