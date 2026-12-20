import { describe, expect, it, vi } from "vitest";
import type { HostClient } from "../host/client.ts";
import { BotApiHostError, createBotApiHostPort } from "./botApiHostAdapter.ts";

function clientWith(command: ReturnType<typeof vi.fn>): HostClient {
  return { command } as unknown as HostClient;
}

describe("botApiHostAdapter", () => {
  it("sends the tagged operation and returns only the botApi command value", async () => {
    const result = {
      kind: "status",
      status: {
        botId: "main", enabled: false, keyGeneration: 0, actsAsOwner: false,
        permissionVersion: 0, path: "/v1/bots/main/messages",
      },
    } as const;
    const command = vi.fn().mockResolvedValue({ ok: true, value: { botApi: result } });
    await expect(createBotApiHostPort(clientWith(command)).run({ op: "status", botId: "main" })).resolves.toBe(result);
    expect(command).toHaveBeenCalledWith({ type: "bot_api", request: { op: "status", botId: "main" } });
  });

  it("preserves local_ui_only and redacts a key from a refused write", async () => {
    const command = vi.fn().mockResolvedValue({
      ok: false,
      error: {
        code: "not_allowed", reason: "local_ui_only",
        message: "Local only; do not expose gbak_TestSecret_123", retryable: false,
      },
    });
    const call = createBotApiHostPort(clientWith(command)).run({ op: "enable", botId: "main" });
    await expect(call).rejects.toMatchObject({ reason: "local_ui_only" });
    await expect(call).rejects.not.toThrow("gbak_TestSecret_123");
  });

  it("fails clearly when an older host omits botApi", async () => {
    const command = vi.fn().mockResolvedValue({ ok: true, value: {} });
    const call = createBotApiHostPort(clientWith(command)).run({ op: "status", botId: "main" });
    await expect(call).rejects.toBeInstanceOf(BotApiHostError);
    await expect(call).rejects.toMatchObject({ reason: "no_answer" });
  });
});
