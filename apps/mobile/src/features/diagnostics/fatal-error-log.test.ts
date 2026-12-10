import { describe, expect, it, vi } from "vite-plus/test";

import { mergeCrashRecords, type StartupCrashRecord } from "./crash-log-model";
import {
  FATAL_ERROR_LOG_WINDOW_MS,
  fatalErrorCrashRecords,
  installFatalErrorRecorder,
  pruneRecordedFatalErrors,
  readRecordedFatalErrors,
  recordFatalError,
  redactFatalErrorText,
  type ExceptionReporter,
  type FatalErrorLogFile,
} from "./fatal-error-log";

function memoryFile(initial: string | null = null) {
  let text = initial;
  const file: FatalErrorLogFile = {
    read: () => text,
    write: (next) => {
      text = next;
    },
  };
  return { file, text: () => text };
}

/** ExceptionsManager stand-in; raise calls the method as React Native's callers do, at call time. */
function errorUtils(previous: (error: unknown, isFatal: boolean) => void) {
  const utils: ExceptionReporter = { handleException: previous };
  return { utils, raise: (error: unknown, isFatal: boolean) => utils.handleException(error, isFatal) };
}

describe("installFatalErrorRecorder", () => {
  it("writes a fatal error to the log before the replaced handler takes the app down", () => {
    const log = memoryFile();
    const order: string[] = [];
    const previous = vi.fn(() => order.push(log.text() === null ? "handler-before-write" : "handler"));
    const { utils, raise } = errorUtils(previous);
    installFatalErrorRecorder(utils, log.file, () => 1_000);

    const error = new TypeError("Cannot read property 'uri' of undefined");
    raise(error, true);

    expect(order).toEqual(["handler"]);
    expect(previous).toHaveBeenCalledOnce();
    expect(previous).toHaveBeenCalledWith(error, true);
    expect(readRecordedFatalErrors(log.file, 1_000)).toEqual([
      {
        timestamp: 1_000,
        message: "TypeError: Cannot read property 'uri' of undefined",
        stack: error.stack,
      },
    ]);
  });

  it("leaves non-fatal errors to the replaced handler alone", () => {
    const log = memoryFile();
    const previous = vi.fn();
    const { utils, raise } = errorUtils(previous);
    installFatalErrorRecorder(utils, log.file, () => 1_000);

    raise(new Error("soft"), false);

    expect(log.text()).toBeNull();
    expect(previous).toHaveBeenCalledWith(expect.any(Error), false);
  });

  it("still hands the error on when the log cannot be written", () => {
    const previous = vi.fn();
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    const { utils, raise } = errorUtils(previous);
    installFatalErrorRecorder(
      utils,
      { read: () => null, write: () => { throw new Error("disk full"); } },
      () => 1_000,
    );

    raise("boom", true);

    expect(previous).toHaveBeenCalledWith("boom", true);
    expect(warn).toHaveBeenCalledOnce();
    warn.mockRestore();
  });

  it("keeps the newest five records, bounds long text and masks credentials", () => {
    const log = memoryFile();
    let now = 0;
    const { utils, raise } = errorUtils(() => {});
    installFatalErrorRecorder(utils, log.file, () => now);

    for (let index = 1; index <= 6; index += 1) {
      now = index;
      raise(new Error(`crash ${index}`), true);
    }
    now = 7;
    raise(
      new Error(
        "fetch https://hub.example/pair?token=s3cr3t&x=1#token=abc Bearer eyJhbGc.x.y " + "z".repeat(2_000),
      ),
      true,
    );

    const records = readRecordedFatalErrors(log.file, 7) ?? [];
    expect(records.map((record) => record.timestamp)).toEqual([3, 4, 5, 6, 7]);
    const last = records.at(-1)!;
    expect(last.message).toContain("?token=***&x=1#token=***");
    expect(last.message).toContain("Bearer ***");
    expect(last.message).not.toContain("s3cr3t");
    expect(last.message).not.toContain("eyJhbGc");
    expect(last.message).toMatch(/… \(\d+ more characters\)$/);
    expect(last.stack).not.toContain("s3cr3t");
  });
});

describe("readRecordedFatalErrors", () => {
  it("drops records older than the window and reads a damaged log as unreadable", () => {
    const now = FATAL_ERROR_LOG_WINDOW_MS + 10;
    const log = memoryFile(
      JSON.stringify([
        { timestamp: 5, message: "old", stack: "" },
        { timestamp: now - 1, message: "new", stack: "" },
        { timestamp: "x", message: 1 },
      ]),
    );
    expect(readRecordedFatalErrors(log.file, now)?.map((record) => record.message)).toEqual(["new"]);
    expect(readRecordedFatalErrors(memoryFile("{not json").file, now)).toBeNull();
    expect(readRecordedFatalErrors(memoryFile(null).file, now)).toEqual([]);
  });

  it("replaces a damaged log with the new record", () => {
    const log = memoryFile("{not json");
    recordFatalError(log.file, new Error("boom"), 5);
    expect(readRecordedFatalErrors(log.file, 5)?.map((record) => record.message)).toEqual(["Error: boom"]);
  });

  it("prunes expired records from the device and leaves a current log untouched", () => {
    const now = FATAL_ERROR_LOG_WINDOW_MS + 10;
    const current = JSON.stringify([{ timestamp: now - 1, message: "new", stack: "" }]);
    const log = memoryFile(JSON.stringify([{ timestamp: 5, message: "old", stack: "" }, ...JSON.parse(current)]));
    pruneRecordedFatalErrors(log.file, now);
    expect(log.text()).toBe(current);

    const write = vi.fn();
    pruneRecordedFatalErrors({ read: () => current, write }, now);
    expect(write).not.toHaveBeenCalled();
    pruneRecordedFatalErrors({ read: () => "{not json", write }, now);
    expect(write).not.toHaveBeenCalled();
  });
});

describe("crash rows", () => {
  const recorded = fatalErrorCrashRecords([
    {
      timestamp: 10_000,
      message: "TypeError: boom",
      stack: "TypeError: boom\n    at onBarcodeScanned (address at index.bundle:1:2)\n    at emit (native)",
    },
  ]);

  it("turns a recorded error into a row with its frames", () => {
    expect(recorded).toEqual([
      {
        timestamp: 10_000,
        description: "TypeError: boom",
        frames: ["onBarcodeScanned (address at index.bundle:1:2)", "emit (native)"],
        detail: "Description: TypeError: boom\nTypeError: boom\n    at onBarcodeScanned (address at index.bundle:1:2)\n    at emit (native)",
      },
    ]);
  });

  it("shows a launch crash both logs caught once, keeping the expo-updates record", () => {
    const startup: StartupCrashRecord = {
      timestamp: 10_400,
      description: "TypeError: boom",
      frames: [],
      detail: "from expo-updates",
    };
    expect(mergeCrashRecords([startup], recorded)).toEqual([startup]);
    const later = fatalErrorCrashRecords([{ timestamp: 200_000, message: "TypeError: boom", stack: "" }]);
    expect(mergeCrashRecords([startup], later).map((record) => record.timestamp)).toEqual([200_000, 10_400]);
  });
});


describe("redactFatalErrorText", () => {
  it("masks credentials inside an encoded GOAT pairing link and nested links", () => {
    const text = [
      "pair failed: goat2://pair?pairingUrl=https%3A%2F%2Fremote.example.com%2Fpair%23token%3Dpairing-secret-1",
      "double: goat2://pair?pairingUrl=https%253A%252F%252Fh%252Fpair%2523token%253Dpairing-secret-2",
      "pen: goat2://pair?pen=pen-secret-3 and https://h/x?a=1&token=plain-secret-4#token=hash-secret-5",
    ].join("\n");
    const redacted = redactFatalErrorText(text);
    for (const secret of ["pairing-secret-1", "pairing-secret-2", "pen-secret-3", "plain-secret-4", "hash-secret-5"]) {
      expect(redacted).not.toContain(secret);
    }
    expect(redacted).toContain("goat2://pair?pairingUrl=***");
    expect(redacted).toContain("?a=1&token=***#token=***");
  });
});

