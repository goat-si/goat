// @vitest-environment jsdom
// TS-2 peer action matrix: every peer row on the join list is one button, whatever the caller can do with it. A GOAT
// machine that answers starts the code join; a computer whose GOAT does not answer yet opens Add a machine over SSH, or
// scans again; with neither available the row is left out (no row a person can click without anything happening).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { OnboardingJoinPeer, type DiscoveredPeer, type OnboardingJoinPeerProps, type UnreachablePeer } from "./OnboardingJoinPeer.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  document.body.innerHTML = "";
});

const goat: DiscoveredPeer = { id: "100.64.0.20", name: "studio", source: "tailnet", online: true, addressHint: "100.64.0.20" };
const sshOnly: UnreachablePeer = { id: "100.64.0.21", name: "mini", windows: false };
const windows: UnreachablePeer = { id: "100.64.0.22", name: "tower", windows: true };

function render(props: Partial<OnboardingJoinPeerProps>) {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  act(() => root.render(<OnboardingJoinPeer peers={[goat]} unreachable={[sshOnly, windows]} onConnectPeer={() => {}} {...props} />));
  return container;
}

/** Rows a person sees without a button in them: dead rows. */
const deadRows = (c: HTMLElement) => [...c.querySelectorAll("li")].filter((li) => li.querySelector("button") === null);

describe("join list rows", () => {
  it.each([
    ["SSH and rescan", { onSshPeer: () => {}, onRescan: () => {} }],
    ["rescan only", { onRescan: () => {} }],
    ["no action for unreachable peers", {}],
  ] as const)("has no dead row (%s)", (_label, handlers) => {
    const container = render(handlers);
    expect(container.querySelectorAll("li").length).toBeGreaterThan(0);
    expect(deadRows(container)).toEqual([]);
  });

  it("a reachable GOAT machine starts the code join; an SSH-only one opens Add a machine with its address", () => {
    const onConnectPeer = vi.fn();
    const onSshPeer = vi.fn();
    const container = render({ onConnectPeer, onSshPeer, onRescan: () => {} });
    act(() => container.querySelector<HTMLButtonElement>('[data-peer-connect="100.64.0.20"]')!.click());
    expect(onConnectPeer).toHaveBeenCalledWith(goat);
    act(() => container.querySelector<HTMLButtonElement>('[data-peer-ssh="100.64.0.21"]')!.click());
    expect(onSshPeer).toHaveBeenCalledWith(sshOnly);
    expect(container.querySelector('[data-peer-ssh="100.64.0.21"]')?.textContent).toContain("Connect over SSH");
  });

  it("leaves unreachable peers out when nothing can be done with them, and still shows the reachable one", () => {
    const container = render({});
    expect(container.querySelector("[data-peer-unreachable]")).toBeNull();
    expect(container.querySelector('[data-peer-connect="100.64.0.20"]')).not.toBeNull();
  });

  it("shows the empty state when only unactionable peers were found", () => {
    const container = render({ peers: [] });
    expect(container.querySelector("[data-onboarding-empty]")).not.toBeNull();
    expect(deadRows(container)).toEqual([]);
  });
});
