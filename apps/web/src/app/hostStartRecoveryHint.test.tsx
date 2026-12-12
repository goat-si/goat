// @vitest-environment jsdom
// #5725: when the desktop host stops for good, the retry hint names a control the platform has. Start Host lives in
// the File menu on every platform (the app-name menu has none), and the Windows and Linux windows hide their menu bar,
// so they are told to quit and reopen GOAT.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { Disconnected } from "./workspaceParts.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const REASON = "goat2-host: host.json: Access is denied. (os error 5)";
const originalPlatform = Object.getOwnPropertyDescriptor(Navigator.prototype, "platform");

afterEach(() => {
  delete (window as { goat2Host?: unknown }).goat2Host;
  if (originalPlatform) Object.defineProperty(Navigator.prototype, "platform", originalPlatform);
  document.body.innerHTML = "";
});

async function hintOn(platform: string): Promise<string> {
  Object.defineProperty(Navigator.prototype, "platform", { configurable: true, get: () => platform });
  (window as { goat2Host?: unknown }).goat2Host = {
    getHostEndpoint: () => ({ wsUrl: null, token: null, status: "down", reason: REASON }),
    onHostEndpointChanged: () => () => {},
  };
  const fake = new FakeHost(demoWorld(), { connect: "never" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(
      createElement(HostProvider, {
        value: { client, now: () => new Date("2026-12-12T19:00:00.000Z"), desktop: true, build: null },
        children: createElement(Disconnected),
      }),
    );
  });
  const text = container.textContent ?? "";
  await act(async () => root.unmount());
  client.close();
  fake.close();
  expect(text).toContain(REASON);
  return text;
}

describe("host startup recovery hint (#5725)", () => {
  it("names File › Start Host in the macOS menu bar", async () => {
    const text = await hintOn("MacIntel");
    expect(text).toContain("File › Start Host");
    expect(text).not.toContain("GOAT › Start Host");
  });

  it("tells Windows and Linux to quit and reopen GOAT, whose window hides the menu bar", async () => {
    for (const platform of ["Win32", "Linux x86_64"]) {
      const text = await hintOn(platform);
      expect(text, platform).toContain("Quit GOAT and open it again");
      expect(text, platform).not.toContain("Start Host");
    }
  });
});

