import { describe, expect, it } from "vite-plus/test";
import { GOAT_BOT_CONNECTION_LOST, goatBotSendFailureReason } from "./sendFailure.ts";

describe("goatBotSendFailureReason", () => {
  it("keeps a safe host sentence and extracts supported errors", () => {
    expect(
      goatBotSendFailureReason(new Error("Pool brain is still preparing on this computer")),
    ).toBe("Pool brain is still preparing on this computer");
    expect(goatBotSendFailureReason({ detail: "  Error: Please   retry\nextra" })).toBe(
      "Please retry",
    );
    expect(goatBotSendFailureReason({ reason: "Not ready" })).toBe("Not ready");
  });
  it("normalizes transport failures", () => {
    for (const message of [
      "Network request failed",
      "Failed to fetch",
      "Load failed",
      "ECONNRESET",
      "ECONNREFUSED",
      "ETIMEDOUT",
      "ENOTFOUND",
      "EAI_AGAIN",
      "socket hang up",
      "WebSocket was closed",
      "connection was lost",
    ])
      expect(goatBotSendFailureReason(message)).toBe(GOAT_BOT_CONNECTION_LOST);
  });
  it("drops unsafe diagnostics and interruptions", () => {
    for (const message of [
      "",
      "[object Object]",
      "at run (file:1:2)",
      "TypeError: bad",
      "ReferenceError: bad",
      "SyntaxError: bad",
      "RangeError: bad",
      "URIError: bad",
      "JSON Parse error: bad",
      "Unexpected token x in JSON",
      "Unexpected end of JSON",
      "<!doctype html>",
      "<html>",
      "AbortError: aborted",
      "operation interrupted",
    ])
      expect(goatBotSendFailureReason(message)).toBeNull();
  });
  it("redacts credentials and home folders and caps length", () => {
    const value = goatBotSendFailureReason(
      "Bearer abc sk-123 github_pat_123 token=abc https://u:p@example.com /Users/jun /home/jun C:\\Users\\jun",
    );
    expect(value).toBe(
      "Bearer [redacted] [redacted] [redacted] token=[redacted] https://example.com ~ ~ ~",
    );
    expect(goatBotSendFailureReason("a".repeat(161))).toBe(`${"a".repeat(159)}…`);
    expect(goatBotSendFailureReason(`secret ${"a1".repeat(20)}`)).toBe("secret [redacted]");
    expect(goatBotSendFailureReason("pk-123 ghp_123 gho_123 ghs_123 xoxb-123 key=a secret=b password=c auth=d")).toBe(
      "[redacted] [redacted] [redacted] [redacted] [redacted] key=[redacted] secret=[redacted] password=[redacted] auth=[redacted]",
    );
    expect(goatBotSendFailureReason({ name: "AbortError", message: "operation cancelled" })).toBeNull();
  });
});
