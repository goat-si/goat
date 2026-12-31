// @vitest-environment jsdom
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { V1I18n } from "../../i18n.tsx";
import type { HostClient } from "../../host/client.ts";
import { RoutineCreatePanel } from "./RoutineCreatePanel.tsx";
import type { RoutineAppEventSchedule, RoutineEntry } from "./types.ts";
import type { AppEventCatalogItem, AppEventProvider } from "@goat2/contracts-rs";
import "../../i18n/groups/settings.ts";
import {
  APP_EVENT_PROVIDERS,
  AppEventTriggerForm,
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

  it("keeps the saved account and payload filters on an edit of the same event source", () => {
    const saved: RoutineAppEventSchedule = {
      type: "app_event", provider: "discord", connectionId: "discord-1", accountId: "team",
      eventType: "message", config: {}, sameConversation: false, filters: [{ path: "body.kind", op: "exists" }] };
    const source = connection("discord");
    delete source.accountId;
    const edit = valueFor("discord", { connection: source, eventType: "message", coalesceWindowSeconds: 30 });
    expect(buildAppEventSchedule(edit, saved)).toEqual({ ok: true, schedule: { ...saved, coalesceWindowSeconds: 30 } });
    const switched = valueFor("github");
    expect(buildAppEventSchedule(switched, saved)).toEqual({ ok: false, errorKey: "chooseFilters" });
    expect(buildAppEventSchedule({ ...switched, filterChoice: "keep" }, saved)).toMatchObject({ schedule: { filters: saved.filters } });
    const removed = buildAppEventSchedule({ ...switched, filterChoice: "remove" }, saved);
    expect(removed).toMatchObject({ ok: true, schedule: { provider: "github" } });
    if (removed.ok) expect(removed.schedule).not.toHaveProperty("filters");
    for (const provider of ["sidecar", "connector"] as const) {
      const config = { channelIds: ["inbox"], keywords: ["review, please"] };
      const prior = { ...saved, provider, connectionId: provider + "-1", config };
      expect(buildAppEventSchedule(valueFor(provider, { config }), prior)).toMatchObject({ ok: true, schedule: { config } });
      const appended = valueFor(provider, { config, listText: { keywords: "review, please\nship" } });
      expect(buildAppEventSchedule(appended, prior)).toMatchObject({ schedule: { config: { keywords: ["review, please", "ship"] } } });
    }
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
    const fileRule = valueFor("email", { config: {}, coalesceWindowSeconds: 45 });
    const saved: RoutineAppEventSchedule = { type: "app_event", provider: "email", connectionId: "email-1", eventType: "*", sameConversation: false, config: {} };
    expect(buildAppEventSchedule(fileRule, saved)).toEqual({ ok: true, schedule: { ...saved, coalesceWindowSeconds: 45 } });
    for (const config of [{ subjectContains: "release" }, { requireVerifiedAuth: true }]) {
      expect(buildAppEventSchedule({ ...fileRule, config }, saved)).toEqual({ ok: false, errorKey: "sendersRequired" });
      const replacement = { ...fileRule, config, listText: { allowedSenders: "@example.com" } };
      expect(buildAppEventSchedule(replacement, saved)).toMatchObject({ ok: true, schedule: { config: { ...config, allowedSenders: ["@example.com"] } } });
    }
    expect(buildAppEventSchedule(fileRule, { ...saved, config: { allowedSenders: ["alice@example.com"] } })).toMatchObject({ ok: false, errorKey: "sendersRequired" });
    expect(buildAppEventSchedule(valueFor("email", { listText: { allowedSenders: " , " } }))).toEqual({ ok: false, errorKey: "sendersRequired" });
  });

  it("exposes the provider event contract", () => {
    expect(appEventTypes("email", null)).toEqual(["email.received"]);
    expect(appEventTypes("slack", null)).toEqual(["message", "message.direct", "app_mention", "reaction_added"]);
    expect(appEventTypes("discord", null)).toEqual(["message", "message.direct"]);
    expect(appEventTypes("telegram", null)).toEqual(["message", "message.direct"]);
    expect(appEventTypes("github", connection("github"))).toEqual(["push", "pull_request", "issues", "release", "workflow_run"]);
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

  it("waits for the original connection before accepting trigger edits", async () => {
    const catalog = Promise.withResolvers<unknown>();
    const hostClient = { getSnapshot: () => ({ connection: "open" }), command: () => catalog.promise } as unknown as HostClient;
    const schedule: RoutineAppEventSchedule = { type: "app_event", provider: "discord", connectionId: "discord-1", eventType: "message.direct", sameConversation: false, config: {} };
    const editing = { id: "task", title: "Direct", prompt: "Review", schedule, boundThreadId: null, notificationPolicy: "all_runs" } as RoutineEntry;
    await act(async () => root.render(<V1I18n><RoutineCreatePanel editing={editing} locale="en" hostClient={hostClient}
      bots={[]} onCancel={() => {}} onUpdate={async () => { throw new Error("Unexpected save"); }} /></V1I18n>));
    const wait = document.querySelector<HTMLInputElement>("[data-app-event-coalesce]")!;
    expect(wait.matches(":disabled")).toBe(true);
    await act(async () => catalog.resolve({ ok: true, value: { appEventCatalog: [connection("discord")] } }));
    expect(wait.matches(":disabled")).toBe(false);
    expect(document.querySelector<HTMLSelectElement>("[data-app-event-connection]")?.value).toBe("discord-1");
    expect(document.querySelector<HTMLSelectElement>("[data-app-event-type]")?.value).toBe("message.direct");
  });

  it("keeps a comma inside a saved keyword when another is added", async () => {
    const source = connection("sidecar");
    let draft = valueFor("sidecar", { connection: source, config: { keywords: ["review, please"] } });
    await act(async () => root.render(<AppEventTriggerForm value={draft} catalog={[source]} locale="en"
      copy={getRoutinesCopy("en")} onChange={(value) => { draft = value; }} />));
    const field = mount.querySelector<HTMLTextAreaElement>('[data-app-event-list="keywords"]')!;
    expect(field.value).toBe("review, please");
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(field, field.value + "\nship");
      field.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(buildAppEventSchedule(draft)).toMatchObject({ schedule: { config: { keywords: ["review, please", "ship"] } } });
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
