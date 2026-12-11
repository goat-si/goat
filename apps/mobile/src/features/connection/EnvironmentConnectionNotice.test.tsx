// @vitest-environment jsdom
import { EnvironmentId } from "@goat2/contracts";
import type { EnvironmentConnectionPresentation } from "@goat2/client-runtime/connection";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: ({ children, ...props }: Record<string, unknown>) =>
    React.createElement("div", props, children as React.ReactNode),
}));

vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children, ...props }: Record<string, unknown>) =>
    React.createElement("span", props, children as React.ReactNode),
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: () => null,
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/Button", () => ({
  Button: (props: { readonly label: string; readonly onPress: () => void }) =>
    React.createElement("button", { type: "button", onClick: props.onPress }, props.label),
}));
vi.mock("./ConnectionTraceId", () => ({ ConnectionTraceId: () => null }));

vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (template: string, vars?: Record<string, string | number>) =>
    template.replace(/\{(\w+)\}/g, (_, k) => String(vars?.[k] ?? "")),
}));

const PRO = EnvironmentId.make("macbook-pro");
const STUDIO = EnvironmentId.make("mac-studio");
const AIR = EnvironmentId.make("macbook-air");

const fixture = vi.hoisted(() => ({
  failover: {
    preferredHubId: null as string | null,
    activeHubId: null as string | null,
    failedOver: false,
    failbackProbeId: null as string | null,
  },
  environments: [] as Array<{
    environmentId: string;
    environmentLabel: string;
    connectionState: string;
  }>,
}));
vi.mock("../../connection/one-hop-demand-instance", () => ({
  mobileOneHopDemand: {
    subscribe: () => () => {},
    hubFailover: () => fixture.failover,
  },
}));
vi.mock("../../state/workspace", () => ({
  useWorkspaceState: () => ({ environments: fixture.environments }),
}));

import React from "react";
import { EnvironmentConnectionNotice } from "./EnvironmentConnectionNotice";

const roots: Root[] = [];
afterEach(() => {
  while (roots.length > 0) {
    const root = roots.pop()!;
    act(() => root.unmount());
  }
  fixture.failover = {
    preferredHubId: null,
    activeHubId: null,
    failedOver: false,
    failbackProbeId: null,
  };
  fixture.environments = [];
});

function renderNotice(label: string, connection: EnvironmentConnectionPresentation): string {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  roots.push(root);
  act(() => {
    root.render(
      <EnvironmentConnectionNotice
        environmentLabel={label}
        connection={connection}
        resourceName="review"
        onRetry={() => {}}
      />,
    );
  });
  return host.textContent ?? "";
}

function failOverToStudio(proState: string, probing = false) {
  fixture.failover = {
    preferredHubId: PRO,
    activeHubId: STUDIO,
    failedOver: true,
    failbackProbeId: probing ? PRO : null,
  };
  fixture.environments = [
    { environmentId: PRO, environmentLabel: "MacBook Pro", connectionState: proState },
    { environmentId: STUDIO, environmentLabel: "Mac Studio", connectionState: "connected" },
    { environmentId: AIR, environmentLabel: "MacBook Air", connectionState: "reconnecting" },
  ];
}

describe("EnvironmentConnectionNotice", () => {
  it("shows the generic copy when no standby Hub is serving", () => {
    const text = renderNotice("MacBook Pro", { phase: "error", error: null, traceId: null });
    expect(text).toContain("MacBook Pro is unavailable");
    expect(text).toContain("Reconnect the environment to load the review.");
    expect(text).not.toContain("standby");
  });

  it("tells the person they are on the standby Hub when the offline Hub's resource is open", () => {
    failOverToStudio("error");
    const text = renderNotice("MacBook Pro", { phase: "error", error: null, traceId: null });
    expect(text).toContain("MacBook Pro is unavailable");
    expect(text).toContain("The review will load when MacBook Pro is back.");
    expect(text).toContain("Connected through standby Hub Mac Studio");
    expect(text).not.toContain("Reconnect the environment");
  });

  it("adds the standby Hub and the Hub's recovery to another machine's notice", () => {
    failOverToStudio("connecting", true);
    const text = renderNotice("MacBook Air", {
      phase: "reconnecting",
      error: null,
      traceId: null,
    });
    expect(text).toContain("Reconnecting to MacBook Air…");
    expect(text).toContain("Connected through standby Hub Mac Studio");
    expect(text).toContain("Checking whether MacBook Pro is back.");
  });

  it("keeps the phone-offline notice free of standby copy", () => {
    failOverToStudio("error");
    const text = renderNotice("MacBook Air", { phase: "offline", error: null, traceId: null });
    expect(text).toContain("You are offline");
    expect(text).not.toContain("standby");
  });
});
