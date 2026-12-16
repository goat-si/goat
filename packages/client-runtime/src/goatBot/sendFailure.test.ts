import { describe, expect, it } from "vite-plus/test";
import { goatBotSendFailureReason } from "./sendQueue.ts";

describe("goatBotSendFailureReason", () => {
  it("accepts only closed categories, never arbitrary error text", () => {
    for (const category of ["connection", "preparing", "provider", "rejected", "unknown_delivery"])
      expect(goatBotSendFailureReason({ sendFailureCategory: category })).toBe(category);
    for (const error of [new Error("secret text"), "connection lost with private text", { sendFailureCategory: "secret" }, null])
      expect(goatBotSendFailureReason(error)).toBeNull();
  });
});
