import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vite-plus/test";

describe("GoatWatchBridge native module invariants", () => {
  it("runs WCSession calls on a dedicated serial queue, enforces <= 4096 bytes, and handles transferUserInfo", () => {
    const swift = readFileSync(
      fileURLToPath(new URL("./ios/GoatWatchBridgeModule.swift", import.meta.url)),
      "utf8",
    );
    expect(swift).toContain("WatchConnectivity");
    expect(swift).toContain("maxApplicationContextBytes = 4096");
    expect(swift).toContain("DispatchQueue(label:");
    expect(swift).toContain(".runOnQueue(");
    expect(swift).toContain("didReceiveUserInfo");
    expect(swift).toContain("onWatchApprovalReply");
    expect(swift).not.toContain("DispatchQueue.main.sync");
    expect(swift).not.toContain("DispatchSemaphore");
  });
});
