import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vite-plus/test";

describe("GoatWatchBridge native module invariants", () => {
  it("runs WCSession calls and delegate callbacks on a dedicated serial queue, enforces <= 4096 bytes, and defers sendMessage ACK until JS settles", () => {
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
    expect(swift).toContain('AsyncFunction("acknowledgeApprovalReply")');
    expect(swift).toContain("OnStartObserving");
    expect(swift).toContain("bufferedUserInfoReplies");
    expect(swift).toContain('"no_listener"');
    expect(swift).toContain("queue.async");
    expect(swift).toContain("WCSession.default.delegate = nil");
    expect(swift).not.toContain("DispatchQueue.main.sync");
    expect(swift).not.toContain("DispatchSemaphore");
  });
});
