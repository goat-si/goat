// traceFromV1Terminal against v1's own terminal payload schemas. Run in a v1 export copy like the
// runner (run-v1.sh --unit copies this directory).
import {
  TerminalAttachInput,
  TerminalCwdNotFoundError,
  TerminalOpenInput,
  TerminalResizeInput,
  TerminalSessionLookupError,
  TerminalWriteInput,
} from "@goat/contracts";
import * as Cause from "effect/Cause";
import * as Exit from "effect/Exit";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { describe, expect, it } from "vite-plus/test";

import { terminalPayload, traceFromV1Terminal, v1DecodeRefusal, v1ManagerRefusal, v1ManagerTerminal } from "./traceFromV1Terminal.ts";

const schemas: Record<string, any> = {
  "terminal.write": TerminalWriteInput,
  "terminal.resize": TerminalResizeInput,
  "terminal.attach": TerminalAttachInput,
  "terminal.open": TerminalOpenInput,
};
/** The refusal v1's payload decode gives a step, or "decodes". */
const refusal = (step: any) => {
  const { method, payload } = terminalPayload({ thread: "main", terminal: "t1", ...step }, "thread:m", "/work");
  const exit = Schema.decodeUnknownExit(schemas[method])(payload);
  if (Exit.isSuccess(exit)) return "decodes";
  return v1DecodeRefusal((Option.getOrUndefined(Cause.findErrorOption(exit.cause)) as any).issue);
};

describe("terminal payload decode", () => {
  it("names v1's input bounds, counted in UTF-16 units", () => {
    expect(refusal({ do: "terminal_input", id: "a", data: "" })).toBe("input_empty");
    expect(refusal({ do: "terminal_input", id: "a", data: "x", repeat: 65_537 })).toBe("input_too_long");
    expect(refusal({ do: "terminal_input", id: "a", data: "\u{1F600}", repeat: 32_769 })).toBe("input_too_long");
    expect(refusal({ do: "terminal_input", id: "a", data: "\u{1F600}", repeat: 32_768 })).toBe("decodes");
    expect(refusal({ do: "terminal_input", id: "a", data: "x", repeat: 65_536 })).toBe("decodes");
    expect(refusal({ do: "terminal_input", id: "a", data: "x", malformed: { data: 42 } })).toBe("bad_frame");
  });

  it("names v1's grid bounds on resize, attach and open, and sizes of the wrong type", () => {
    for (const d of ["terminal_resize", "terminal_subscribe", "terminal_open"]) {
      expect(refusal({ do: d, id: "a", cols: 0, rows: 24 })).toBe("grid_out_of_range");
      expect(refusal({ do: d, id: "a", cols: 80, rows: 0 })).toBe("grid_out_of_range");
      expect(refusal({ do: d, id: "a", cols: 1001, rows: 24 })).toBe("grid_out_of_range");
      expect(refusal({ do: d, id: "a", cols: 80, rows: 501 })).toBe("grid_out_of_range");
      expect(refusal({ do: d, id: "a", cols: 1000, rows: 500 })).toBe("decodes");
      expect(refusal({ do: d, id: "a", cols: 80, rows: 24, malformed: { cols: "80" } })).toBe("bad_frame");
      expect(refusal({ do: d, id: "a", cols: 80, rows: 24, malformed: { rows: 80.5 } })).toBe("bad_frame");
    }
  });

  it("calls a refusal it cannot name other", () => {
    expect(v1DecodeRefusal({ _tag: "MissingKey" })).toBe("other");
    expect(refusal({ do: "terminal_input", id: "a", terminal: " ", data: "x" })).toBe("other");
    expect(v1ManagerRefusal("TerminalSessionLookupError")).toBe("unknown_terminal");
    expect(v1ManagerRefusal("TerminalCwdNotFoundError")).toBe("cwd_not_found");
    expect(v1ManagerRefusal("TerminalNotRunningError")).toBe("other");
  });

  it("takes a manager refusal's terminal from v1's error", () => {
    expect(v1ManagerTerminal(new TerminalSessionLookupError({ threadId: "thread:m", terminalId: "t7" }))).toBe("t7");
    expect(v1ManagerTerminal(new TerminalCwdNotFoundError({ cwd: "/work/missing" }))).toBeUndefined();
  });

  it("builds payloads: an open gets the step id and a folder under the workspace", () => {
    expect(terminalPayload({ do: "terminal_open", id: "o1", thread: "main", cols: 1, rows: 2, cwd: "missing" }, "thread:m", "/work"))
      .toEqual({ method: "terminal.open", payload: { threadId: "thread:m", terminalId: "o1", cwd: "/work/missing", cols: 1, rows: 2 } });
    expect(() => terminalPayload({ do: "terminal_open", id: "o1", cols: 1, rows: 2, malformed: { data: 1 } }, "t", "/w")).toThrow();
    expect(() => terminalPayload({ do: "start", id: "s" }, "t", "/w")).toThrow();
  });
});

describe("terminal trace", () => {
  it("numbers refusals in step order and keeps an open's refusal without a terminal", () => {
    const t = traceFromV1Terminal({
      scenario: { name: "s" },
      refusals: [
        { thread: "main", step: "a", code: "input_empty", terminal: "t1" },
        { thread: "main", step: "b", code: "cwd_not_found" },
      ],
    });
    expect(t.outcome).toEqual({ outcome: "ok" });
    expect(t.events).toEqual([
      { seq: 1, kind: "terminal.refused", thread: "main", step: "a", code: "input_empty", terminal: "t1" },
      { seq: 2, kind: "terminal.refused", thread: "main", step: "b", code: "cwd_not_found" },
    ]);
    expect(traceFromV1Terminal({ scenario: { name: "s" }, refusals: [], failure: "boom" }).outcome).toEqual({ outcome: "error", reason: "boom" });
  });
});
