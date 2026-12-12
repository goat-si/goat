// @vitest-environment jsdom
// #5624: a desktop host that could not bind its port showed goat2-host's raw stderr line and a generic menu hint. With
// the desktop's structured reasonKind the disconnected view names the cause in the person's language, says what to do
// (quit the other app, File › Start Host, or GOAT2_HOST_PORT), and keeps the raw line under Technical details.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import ko from "../i18n/translations/ko.ts";
import { Disconnected } from "./workspaceParts.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const BUSY = "goat2-host: port 3874 is already used by another server on this machine (Address already in use (os error 48))";
const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  setWebLocaleForTest(null);
  delete (window as { goat2Host?: unknown }).goat2Host;
  document.body.innerHTML = "";
});

function render(endpoint: Record<string, unknown>): HTMLElement {
  (window as { goat2Host?: unknown }).goat2Host = { getHostEndpoint: () => endpoint, onHostEndpointChanged: () => () => {} };
  const fake = new FakeHost(demoWorld(), { connect: "never" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: true, build: null }}>
        <Disconnected />
      </HostProvider>,
    );
  });
  cleanups.push(() => {
    act(() => root.unmount());
    client.close();
    container.remove();
  });
  return container;
}

describe("a host whose port is taken (#5624)", () => {
  it("names the port and what to do in Korean, with the raw line kept as technical detail", () => {
    setWebLocaleForTest("ko");
    const container = render({ wsUrl: null, token: null, status: "down", reason: BUSY, reasonKind: "port_busy", port: 3874 });
    const alert = container.querySelector("[role=alert]");
    expect(alert?.textContent).toContain(ko["app.hostPortBusy.title"].replace("{port}", "3874"));
    expect(container.textContent).toContain(ko["app.hostPortBusy.guidance"]);
    expect(container.textContent).not.toContain(ko["app.hostStartMenuHint"]);
    expect(container.textContent).not.toContain(ko["app.hostStartRelaunchHint"]);
    const details = container.querySelector<HTMLDetailsElement>("details[data-host-down-reason]");
    expect(details?.open).toBe(false);
    expect(details?.textContent).toContain(BUSY);
  });

  it("keeps the raw reason and the retry hint for a cause it cannot name", () => {
    const container = render({ wsUrl: null, token: null, status: "down", reason: "host exited code=1" });
    expect(container.querySelector("[data-host-down-reason]")?.textContent).toBe("host exited code=1");
    // #5725: the hint follows the platform (hostStartRecoveryHint.test.tsx); this window reports no macOS platform.
    expect(container.textContent).toContain("Quit GOAT and open it again to retry after fixing the issue.");
  });
});
