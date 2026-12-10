import { beforeEach, expect, it, vi } from "vite-plus/test";

const files = vi.hoisted(() => new Map<string, string>());
const reported = vi.hoisted(() => [] as Array<{ isFatal: boolean; onDisk: string | undefined }>);
// React Native's ExceptionsManager default export: a plain object whose method callers look up at call time.
const exceptionsManager = vi.hoisted(() => ({
  handleException(_error: unknown, isFatal: boolean) {
    reported.push({ isFatal, onDisk: [...files.values()][0] });
  },
}));

vi.mock("react-native/Libraries/Core/ExceptionsManager", () => ({ default: exceptionsManager }));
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
      return Promise.resolve().then(() => {
        files.set(this.uri, text);
      });
    }
    writeSync(text: string) {
      files.set(this.uri, text);
    }
  }
  return { File, Paths: { cache: { uri: "cache" } } };
});

import "./fatal-error-recorder-entry";


// The two callers in React Native 0.88, as they call it.
const errorUtilsGlobalHandler = (error: unknown, isFatal: boolean) =>
  exceptionsManager.handleException(error, isFatal); // Libraries/Core/setUpErrorHandling.js
const rendererOnUncaughtError = (error: unknown) => exceptionsManager.handleException(error, true); // ErrorHandlers.js

beforeEach(() => {
  files.clear();
  reported.length = 0;
});

const recordedMessages = () =>
  (JSON.parse(files.get("cache/fatal-js-errors.json") ?? "[]") as Array<{ message: string }>).map(
    (record) => record.message,
  );

it("has an uncaught throw on disk before React Native reports it and aborts the app", () => {
  errorUtilsGlobalHandler(new TypeError("Cannot read property 'uri' of undefined"), true);

  expect(reported).toHaveLength(1);
  expect(reported[0]!.onDisk).toContain("TypeError: Cannot read property 'uri' of undefined");
  expect(recordedMessages()).toEqual(["TypeError: Cannot read property 'uri' of undefined"]);
});

it("records a render error no boundary caught, which skips the ErrorUtils handler, once", () => {
  rendererOnUncaughtError(new Error("Rendered more hooks than during the previous render."));

  expect(reported).toEqual([
    { isFatal: true, onDisk: expect.stringContaining("Rendered more hooks") },
  ]);
  expect(recordedMessages()).toEqual(["Error: Rendered more hooks than during the previous render."]);
});

it("passes non-fatal reports through without recording them", () => {
  errorUtilsGlobalHandler(new Error("soft"), false);

  expect(reported).toEqual([{ isFatal: false, onDisk: undefined }]);
  expect(files.size).toBe(0);
});

