import { describe, expect, it } from "vitest";
import { UNSUPPORTED_COMMAND_MESSAGE, namesRejectedCommand, rejectedCommandType, unsupportedCommandResult } from "./unsupportedCommand.ts";

describe("unsupported command answers", () => {
  it("builds the unavailable/unsupported command_result with the host's message or the default", () => {
    const error = { code: "unavailable", reason: "unsupported", message: "no such frame", retryable: false };
    expect(unsupportedCommandResult("r1", "no such frame")).toEqual({ type: "command_result", reqId: "r1", ok: false, error });
    expect(unsupportedCommandResult("r2", "")).toMatchObject({ error: { message: UNSUPPORTED_COMMAND_MESSAGE } });
    expect(unsupportedCommandResult("r3", undefined)).toMatchObject({ error: { message: "Unsupported command on this host." } });
  });

  it("reads the command type a host refused from serde's two message shapes", () => {
    expect(rejectedCommandType("not a valid read_client_settings frame: missing field")).toBe("read_client_settings");
    expect(rejectedCommandType("unknown variant `update_client_settings`, expected one of")).toBe("update_client_settings");
    expect(rejectedCommandType("unknown variant 'list_desktop_apps'")).toBe("list_desktop_apps");
    expect(rejectedCommandType('unknown variant "query_usage"')).toBe("query_usage");
    expect(rejectedCommandType("not a valid Frame")).toBeUndefined();
    expect(rejectedCommandType("")).toBeUndefined();
  });

  it("matches named commands by prefix, as the web client always has", () => {
    const appearance = ["read_appearance", "update_appearance"];
    expect(namesRejectedCommand("not a valid read_appearance frame", appearance)).toBe(true);
    expect(namesRejectedCommand("unknown variant `update_appearance`", appearance)).toBe(true);
    expect(namesRejectedCommand("unknown variant 'update_appearance_v2'", appearance)).toBe(true);
    expect(namesRejectedCommand("not a valid rescan_global_skills frame", appearance)).toBe(false);
    expect(namesRejectedCommand("read_appearance is broken", appearance)).toBe(false);
    expect(namesRejectedCommand(undefined, appearance)).toBe(false);
    expect(namesRejectedCommand("not a valid x.y frame", ["x.y"])).toBe(true);
    expect(namesRejectedCommand("not a valid xzy frame", ["x.y"])).toBe(false);
  });
});
