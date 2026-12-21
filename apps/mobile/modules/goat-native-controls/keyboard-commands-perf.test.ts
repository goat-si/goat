import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vite-plus/test";

const swiftPath = path.resolve(import.meta.dirname, "ios/GoatKeyboardCommandsModule.swift");

describe("GoatKeyboardCommandsModule iOS CPU spin guards", () => {
  const source = readFileSync(swiftPath, "utf8");

  it("does not run full-window first-responder DFS from layoutSubviews", () => {
    expect(source).not.toContain("override func layoutSubviews");
  });

  it("equality-guards setEnabledCommands to avoid redundant resign/reclaim cycles", () => {
    expect(source).toContain("guard next != enabledCommands else { return }");
  });

  it("coalesces reclaimFirstResponderIfAvailable and guards detached window == nil", () => {
    expect(source).toContain("private var pendingReclaim = false");
    expect(source).toContain("guard !pendingReclaim, window != nil, !isFirstResponder else { return }");
    expect(source).toContain(
      "guard let window = self.window, !self.isFirstResponder, window.goatFirstResponder == nil",
    );
    expect(source).toContain("UIWindow.didBecomeKeyNotification");
    expect(source).toContain("UIResponder.keyboardDidHideNotification");
  });
});
