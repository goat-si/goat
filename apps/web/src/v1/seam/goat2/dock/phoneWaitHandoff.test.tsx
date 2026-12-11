// @vitest-environment jsdom
// A phone authentication wait (Face ID, Touch ID or passcode on a phone the agent drives) reaches the
// dock and the Inbox as a handoff request with a phone target; both render it through toDockHandoff
// and HandoffCard with Resume, Take over and Stop.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId } from "@goat2/contracts";
import { HandoffCard } from "../../components/chat/HandoffCard.tsx";
import { toDockHandoff } from "./dockItems.ts";
import type { Goat2DockHandoffEntry, Goat2OpenRequest } from "./requests.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.innerHTML = "";
});

function phoneEntry(requestId: string): Goat2DockHandoffEntry {
  const request: Goat2OpenRequest = {
    requestId,
    runId: null,
    itemId: null,
    kind: "handoff",
    summary: "Unlock with Face ID to open Settings",
    context: "Unlock with Face ID to open Settings",
    at: "2026-12-10T10:00:00.000Z",
    handoff: {
      target: { kind: "phone", deviceId: "phone-1" },
      title: "Unlock Jun's iPhone for the agent",
      location: "Face ID, Touch ID or passcode on Jun's iPhone",
    },
  };
  if (!request.handoff) throw new Error("fixture needs a handoff");
  return { request, handoff: request.handoff };
}

function mountCard(entry: Goat2DockHandoffEntry, props: { onResolve: (o: "accept" | "cancel") => Promise<void>; onTakeOver?: () => Promise<void> }) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(
      <HandoffCard
        environmentId={EnvironmentId.make("env-local")}
        handoff={toDockHandoff("t-1", entry, "Handoff")}
        inherited={false}
        layout="dock"
        location={entry.handoff.location}
        onResolve={props.onResolve}
        {...(props.onTakeOver ? { onTakeOver: props.onTakeOver } : {})}
      />,
    );
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return container;
}

const buttonNamed = (root: HTMLElement, name: string) =>
  [...root.querySelectorAll("button")].find((b) => b.textContent?.trim() === name);

describe("phone authentication wait card", () => {
  it("maps a phone target to the phone handoff path", () => {
    const handoff = toDockHandoff("t-1", phoneEntry("phauth_1"), "Handoff");
    expect(handoff.target.path).toBe("handoff.phone");
    expect(handoff.title).toBe("Unlock Jun's iPhone for the agent");
    expect(handoff.reason).toBe("Unlock with Face ID to open Settings");
  });

  it("shows Resume, Take over and Stop and dispatches each", async () => {
    const onResolve = vi.fn().mockResolvedValue(undefined);
    const onTakeOver = vi.fn().mockResolvedValue(undefined);
    const card = mountCard(phoneEntry("phauth_1"), { onResolve, onTakeOver });
    expect(card.textContent).toContain("Phone unlock");
    expect(card.textContent).toContain("Face ID, Touch ID or passcode on Jun's iPhone");
    expect(card.textContent).toContain("Unlock with Face ID to open Settings");
    expect([...card.querySelectorAll("button")].map((b) => b.textContent?.trim())).toEqual(["Take over", "Resume", "Stop"]);

    await act(async () => {
      card.querySelector<HTMLButtonElement>("[data-handoff-take-over]")?.click();
    });
    expect(onTakeOver).toHaveBeenCalledTimes(1);
    await act(async () => {
      buttonNamed(card, "Resume")?.click();
    });
    expect(onResolve).toHaveBeenLastCalledWith("accept");
    expect(card.textContent).toContain("Handed back to the agent.");

    const second = mountCard(phoneEntry("phauth_2"), { onResolve });
    await act(async () => {
      buttonNamed(second, "Stop")?.click();
    });
    expect(onResolve).toHaveBeenLastCalledWith("cancel");
    expect(second.textContent).toContain("Stopped the agent on this phone.");
  });

  it("keeps the wait open and shows the host's refusal when Resume cannot apply", async () => {
    const onResolve = vi.fn().mockRejectedValue(new Error("Unlock the phone; GOAT continues once it sees it unlocked."));
    const card = mountCard(phoneEntry("phauth_3"), { onResolve });
    await act(async () => {
      buttonNamed(card, "Resume")?.click();
    });
    expect(card.querySelector("[role=alert]")?.textContent).toContain("GOAT continues once it sees it unlocked");
    expect(buttonNamed(card, "Resume")).toBeDefined();
    expect(buttonNamed(card, "Stop")).toBeDefined();
  });
});

