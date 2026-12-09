// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  View: (props: { children?: ReactNode; testID?: string; accessibilityLabel?: string }) => (
    <div data-testid={props.testID} aria-label={props.accessibilityLabel}>
      {props.children}
    </div>
  ),
}));
vi.mock("../components/SettingsSection", () => ({
  SettingsSection: (props: { title?: string; footer?: string; children?: ReactNode }) => (
    <section>
      <h2>{props.title}</h2>
      {props.children}
      <footer>{props.footer}</footer>
    </section>
  ),
}));
vi.mock("../../../components/ui/ListRowLayout", () => ({
  ListRowLayout: (props: { label: string; description?: string; detail?: string }) => (
    <p>
      <b>{props.label}</b>
      {props.description ? <i>{props.description}</i> : null}
      {props.detail ? <em>{props.detail}</em> : null}
    </p>
  ),
}));
vi.mock("../../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string, vars?: Record<string, string>) =>
    Object.entries(vars ?? {}).reduce((text, [key, value]) => text.split(`{${key}}`).join(value), source),
}));
vi.mock("./useRemoteLiveAccess", () => ({ useRemoteLiveAccess: () => ({ status: "loading" }) }));

import type { MobileRemoteLiveAccess } from "./remoteLiveAccess.logic";
import { RemoteLiveAccessSectionView } from "./RemoteLiveAccessSection";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let unmount: (() => void) | null = null;
afterEach(() => {
  unmount?.();
  unmount = null;
});

function render(access: MobileRemoteLiveAccess) {
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() => root.render(<RemoteLiveAccessSectionView machine="Studio" access={access} />));
  unmount = () => act(() => root.unmount());
  return container;
}

const row = (container: HTMLElement, surface: string) =>
  container.querySelector(`[data-testid="remote-live-access-${surface}"]`);

describe("RemoteLiveAccessSectionView", () => {
  it("shows each surface's mode read-only and where to change it", () => {
    const container = render({
      status: "supported",
      access: { devices: "off", desktop: "view", browser: "control" },
    });
    expect(container.querySelector("h2")?.textContent).toBe("Live access on Studio");
    expect(row(container, "devices")?.getAttribute("aria-label")).toBe("Devices, Off");
    expect(row(container, "desktop")?.getAttribute("aria-label")).toBe("Desktop, View only");
    expect(row(container, "browser")?.getAttribute("aria-label")).toBe("Browser, Watch and control");
    expect(container.querySelector("footer")?.textContent).toBe(
      "What other machines and paired phones may watch or control. Change it in GOAT on Studio.",
    );
    expect(container.querySelectorAll("button, input")).toHaveLength(0);
  });

  it("keeps the rows in place without modes while the host answers", () => {
    const container = render({ status: "loading" });
    expect(row(container, "desktop")?.getAttribute("aria-label")).toBe("Desktop");
    expect(container.querySelectorAll("em")).toHaveLength(0);
  });

  it("asks to update an older host instead of showing modes it does not enforce", () => {
    const container = render({ status: "outdated" });
    expect(container.textContent).toContain("Update GOAT on Studio");
    expect(container.textContent).toContain("This version does not limit live access from other devices.");
    expect(row(container, "desktop")).toBeNull();
  });

  it("says when the read failed and renders nothing for a GOAT 1 server", () => {
    expect(render({ status: "unavailable" }).textContent).toContain("Could not read live access");
    unmount?.();
    expect(render({ status: "unsupported" }).innerHTML).toBe("");
  });
});
