import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vite-plus/test";

// The iOS half of the suspension lifecycle (PRD Part 12 P12-15) lives in two Expo hooks that need UIKit and
// ExpoModulesCore, so plain Swift tests cannot build them; NativeSuspension itself runs in goat-pen-rs's Swift 6 smoke
// test (scripts/generate-bindings.sh --check). This pins which hook reports which UIApplication moment.
function read(relative: string): string {
  return readFileSync(fileURLToPath(new URL(relative, import.meta.url)), "utf8");
}

/** The body of the first block opened after opener, by brace matching. */
function block(source: string, opener: string): string {
  const start = source.indexOf(opener);
  expect(start, opener).toBeGreaterThanOrEqual(0);
  const open = source.indexOf("{", start);
  let depth = 0;
  for (let index = open; index < source.length; index += 1) {
    if (source[index] === "{") depth += 1;
    if (source[index] === "}" && --depth === 0) return source.slice(open + 1, index);
  }
  throw new Error("unbalanced " + opener);
}

describe("iOS suspension lifecycle hooks", () => {
  const grace = read("./ios/GoatBackgroundGraceSubscriber.swift");
  const quiesce = read("./ios/GoatBackgroundQuiesceModule.swift");

  it("reports launch state, resign, activation and expiration from the app delegate subscriber", () => {
    expect(block(grace, "didFinishLaunchingWithOptions")).toContain(
      "NativeSuspension.shared.launched(inBackground: application.applicationState == .background)",
    );
    const resign = block(grace, "public func applicationWillResignActive(");
    expect(resign.trim().startsWith("NativeSuspension.shared.willResignActive()")).toBe(true);
    expect(block(resign, "beginBackgroundTask(withName:")).toContain("NativeSuspension.shared.backgroundTimeExpiring()");
    expect(block(grace, "public func applicationDidBecomeActive(")).toContain("NativeSuspension.shared.didBecomeActive()");
  });

  it("reports the background (with the task that covers the close) and the return from the quiesce module", () => {
    const background = quiesce.slice(quiesce.indexOf("UIApplication.didEnterBackgroundNotification"));
    expect(block(background, ") { [weak self] _ in")).toContain(
      "NativeSuspension.shared.didEnterBackground(tasks: UIKitBackgroundTasks.shared)",
    );
    const foreground = quiesce.slice(quiesce.indexOf("UIApplication.willEnterForegroundNotification"));
    expect(block(foreground, ") { [weak self] _ in")).toContain("NativeSuspension.shared.willEnterForeground()");
  });

  it("keeps NativeSuspension free of UIKit, Expo and thread-parking calls", () => {
    const suspension = read("./ios/NativeSuspension.swift");
    expect(suspension).not.toMatch(/import (UIKit|ExpoModulesCore)/);
    expect(suspension).not.toMatch(/DispatchSemaphore|\.sync\b|usleep|Thread\.sleep/);
    // The task ends on the end queue (main in the app), and only from the queue that ran the participants.
    expect(suspension).toContain("endQueue.async { open.runner.end(open.id) }");
  });
});
