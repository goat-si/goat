// @vitest-environment jsdom
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { AppEventCatalogItem, AppEventProvider } from "@goat2/contracts-rs";
import "../../i18n/groups/settings.ts";
import {
  APP_EVENT_PROVIDERS,
  AppEventTriggerForm,
  appEventTransportLabel,
  appEventTypes,
  buildAppEventSchedule,
  emptyAppEventTriggerValue,
  type AppEventTriggerValue,
} from "./AppEventTriggerForm.tsx";
import { getRoutinesCopy } from "./copy.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function connection(
  provider: AppEventProvider,
  overrides: Partial<AppEventCatalogItem> = {},
): AppEventCatalogItem {
  return {
    provider,
    connectionId: `${provider}-1`,
    accountId: "account-1",
    label: `${provider} connection`,
    eventTypes: ["*"],
    transport: "push",
    available: true,
    ...overrides,
  };
}

function valueFor(
  provider: AppEventProvider,
  overrides: Partial<AppEventTriggerValue> = {},
): AppEventTriggerValue {
  return {
    ...emptyAppEventTriggerValue(),
    provider,
    connection: connection(provider),
    config: provider === "email" ? { allowedSenders: ["alice@example.com"] } : {},
    ...overrides,
  };
}

describe("buildAppEventSchedule", () => {
  it.each(APP_EVENT_PROVIDERS)("builds a clean schedule for %s", (provider) => {
    const result = buildAppEventSchedule(valueFor(provider, {
      eventType: "*",
      coalesceWindowSeconds: 15,
      sameConversation: true,
    }));
    expect(result).toEqual({
      ok: true,
      schedule: {
        type: "app_event",
        provider,
        connectionId: `${provider}-1`,
        accountId: "account-1",
        eventType: "*",
        config: provider === "email"
          ? { allowedSenders: ["alice@example.com"] }
          : provider === "github" ? { transport: "push" } : {},
        coalesceWindowSeconds: 15,
        sameConversation: true,
      },
    });
  });

  it("builds provider-specific chat and GitHub filters", () => {
    const slack = buildAppEventSchedule(valueFor("slack", {
      listText: { channelIds: " C1, C2 ", keywords: "build, release", emoji: "tada, eyes" },
    }));
    expect(slack).toMatchObject({ ok: true, schedule: { config: {
      channelIds: ["C1", "C2"], keywords: ["build", "release"], emoji: ["tada", "eyes"],
    } } });

    const github = buildAppEventSchedule(valueFor("github", {
      connection: connection("github", { transport: "push" }),
      listText: { repositories: "goat-si/goat, goat-si/goat2", branches: "goat2, main" },
    }));
    expect(github).toMatchObject({ ok: true, schedule: { config: {
      repositories: ["goat-si/goat", "goat-si/goat2"], branches: ["goat2", "main"], transport: "push",
    } } });
  });

  it("requires a connection and email senders", () => {
    expect(buildAppEventSchedule(valueFor("email", { connection: null }))).toEqual({ ok: false, errorKey: "connectionRequired" });
    expect(buildAppEventSchedule(valueFor("email", { listText: { allowedSenders: " , " } }))).toEqual({ ok: false, errorKey: "sendersRequired" });
  });

  it("exposes the provider event contract", () => {
    expect(appEventTypes("email", null)).toEqual(["email.received"]);
    expect(appEventTypes("slack", null)).toEqual(["message", "message.direct", "app_mention", "reaction_added"]);
    expect(appEventTypes("discord", null)).toEqual(["message", "message.direct"]);
    expect(appEventTypes("telegram", null)).toEqual(["message", "message.direct"]);
    expect(appEventTypes("github", connection("github"))).toEqual(["push", "pull_request", "issues", "release", "workflow_run"]);
  });

  it("localizes transport badges", () => {
    expect(appEventTransportLabel(connection("email"))).toBe("Instant");
    expect(appEventTransportLabel(connection("github"))).toBe("Instant (Webhook)");
  });
});

let mount: HTMLDivElement;
let root: Root;
beforeEach(() => {
  mount = document.createElement("div");
  document.body.append(mount);
  root = createRoot(mount);
});
afterEach(() => {
  act(() => root.unmount());
  mount.remove();
});

function setInput(input: HTMLInputElement, value: string) {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

describe("AppEventTriggerForm", () => {
  it("disables providers without an available catalog connection and explains why", async () => {
    const catalog = [
      connection("email"),
      connection("slack", { available: false, unavailableReason: "Sign in required" }),
    ];
    await act(async () => root.render(
      <AppEventTriggerForm
        value={valueFor("email")}
        catalog={catalog}
        locale="en"
        copy={getRoutinesCopy("en")}
        onChange={() => {}}
      />,
    ));
    const provider = mount.querySelector<HTMLSelectElement>("[data-app-event-provider]")!;
    expect(provider.options).toHaveLength(7);
    const slackOption = Array.from(provider.options).find((option) => option.value === "slack");
    expect(slackOption?.disabled).toBe(true);
    expect(slackOption?.textContent).toContain("No available connection");
    const slackConnection = connection("slack", { available: false, unavailableReason: "Sign in required" });
    await act(async () => root.render(
      <AppEventTriggerForm
        value={valueFor("slack", { connection: slackConnection })}
        catalog={[slackConnection]}
        locale="en"
        copy={getRoutinesCopy("en")}
        onChange={() => {}}
      />,
    ));
    expect(mount.querySelector("[data-app-event-connection]")?.textContent).toContain("Sign in required");
  });

  it("preserves raw comma and space editing and splits only while building", async () => {
    let current = valueFor("email");
    function Harness() {
      const [value, setValue] = useState(current);
      current = value;
      return <AppEventTriggerForm
        value={value}
        catalog={[connection("email")]}
        locale="en"
        copy={getRoutinesCopy("en")}
        onChange={setValue}
      />;
    }
    await act(async () => root.render(<Harness />));
    const input = mount.querySelector<HTMLInputElement>('[data-app-event-list="allowedSenders"]')!;
    const raw = "alice@example.com,  @example.com, ";
    await act(async () => setInput(input, raw));
    expect(input.value).toBe(raw);
    expect(current.listText?.allowedSenders).toBe(raw);
    expect(current.config.allowedSenders).toEqual(["alice@example.com"]);
    expect(buildAppEventSchedule(current)).toMatchObject({ ok: true, schedule: {
      config: { allowedSenders: ["alice@example.com", "@example.com"] },
    } });
  });
});
