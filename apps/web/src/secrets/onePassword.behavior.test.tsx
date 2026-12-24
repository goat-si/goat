// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { getIsolatedSecretChips, readIsolatedSecret } from "../composer/composerSecretStore.ts";
import { ComposerAddSecretDialog } from "../composer/ComposerAddSecretDialog.tsx";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { FakeOnePassword } from "../host/fake-host/onePasswordScene.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { OnePasswordAccounts } from "../settings/secrets/OnePasswordAccounts.tsx";
import "../i18n/groups/settings.ts";
import { V1I18n } from "../i18n.tsx";
import { MachineCheckDialog } from "./MachineCheckDialog.tsx";
import { readReference, referencePrefix } from "./onePasswordStore.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const WORK = { id: "work", label: "Work", account: "team.1password.com", vault: "Dev" };
const HOME = { id: "home", account: "my.1password.com" };

let unmount: (() => void) | null = null;
beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
});
afterEach(() => {
  unmount?.();
  unmount = null;
  document.body.innerHTML = "";
  vi.useRealTimers();
});

const settle = () =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(5);
  });

async function mount(node: ReactNode, accounts?: FakeOnePassword) {
  const fake = new FakeHost(demoWorld(), { now: () => "2026-12-24T00:00:00Z" });
  fake.servePhones();
  if (accounts) fake.serveOnePassword(accounts);
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  unmount = () => act(() => root.unmount());
  act(() =>
    root.render(
      <HostProvider value={{ client, rawTransport: fake, now: () => new Date(0), desktop: true, build: null }}>
        <V1I18n>{node}</V1I18n>
      </HostProvider>,
    ),
  );
  await settle();
  const requests = () =>
    fake.received.filter((frame) => frame.type === "secret_providers").map((frame) => ("request" in frame ? frame.request : null));
  return { fake, requests };
}

const find = <T extends HTMLElement>(selector: string) => document.querySelector<T>(selector);

async function press(label: string, within: ParentNode = document) {
  const button = [...within.querySelectorAll("button")].find((item) => item.textContent === label);
  if (!button) throw new Error("no button: " + label);
  act(() => button.click());
  await settle();
}

function fill(label: string, value: string) {
  const id = [...document.querySelectorAll("label")].find((item) => item.textContent === label)?.htmlFor;
  const input = document.getElementById(id ?? "") as HTMLInputElement;
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

describe("1Password accounts in Settings", () => {
  it("shows nothing on a host that does not serve them", async () => {
    const { requests } = await mount(<OnePasswordAccounts />);
    expect(find("[data-one-password-accounts]")).toBeNull();
    expect(requests()).toEqual([]);
  });

  it("adds and edits an account", async () => {
    const { requests } = await mount(<OnePasswordAccounts />, new FakeOnePassword([]));
    await press("Add account");
    fill("Sign-in address or account ID", "team.1password.com");
    fill("Default vault (optional)", "Dev");
    fill("Name in references", "work");
    await press("Save");
    const added = { id: "work", account: "team.1password.com", vault: "Dev" };
    expect(requests().at(-1)).toEqual({ op: "set", account: added, revision: "0" });
    expect(find('[data-one-password-account="work"]')?.textContent).toContain("team.1password.com · Dev");

    await press("Edit");
    fill("Default vault (optional)", "");
    await press("Save");
    expect(requests().at(-1)).toEqual({ op: "set", account: { id: "work", account: "team.1password.com" }, revision: "1" });
    expect(find("[data-one-password-form]")).toBeNull();
  });

  it("keeps the typed fields and reads the list again when somebody else changed it", async () => {
    const accounts = new FakeOnePassword([WORK]);
    await mount(<OnePasswordAccounts />, accounts);
    await press("Add account");
    fill("Name in references", "home");
    fill("Sign-in address or account ID", HOME.account);
    accounts.editElsewhere([]);
    await press("Save");
    expect(find('[role="alert"]')?.textContent).toContain("changed in the meantime");
    expect(find('[data-one-password-account="work"]')).toBeNull();
    await press("Save");
    expect(find('[data-one-password-account="home"]')).not.toBeNull();
  });

  it("does not replace an account when the new one has its name", async () => {
    const { requests } = await mount(<OnePasswordAccounts />, new FakeOnePassword([WORK]));
    await press("Add account");
    fill("Name in references", "work");
    fill("Sign-in address or account ID", HOME.account);
    await press("Save");
    expect(find('[role="alert"]')?.textContent).toBe("That name is already taken.");
    expect(requests()).toEqual([{ op: "list" }]);
  });

  it("says how a test ended", async () => {
    await mount(<OnePasswordAccounts />, new FakeOnePassword([WORK], {}, "signed_out"));
    await press("Test");
    expect(find("[data-one-password-test]")?.dataset.onePasswordTest).toBe("signed_out");
    expect(find("[data-one-password-test]")?.textContent).toContain("Sign in to 1Password");
  });

  it("names what uses an account before it is removed", async () => {
    const uses = { work: [{ kind: "mcp_server", name: "search" }] };
    const { requests } = await mount(<OnePasswordAccounts />, new FakeOnePassword([WORK], uses));
    await press("Remove");
    expect(find("[data-one-password-remove]")?.textContent).toContain("search");
    expect(find('[data-one-password-account="work"]')).not.toBeNull();
    await press("Remove account");
    expect(requests().at(-1)).toEqual({ op: "remove", id: "work", revision: "0", inUseConfirmed: true });
    expect(find('[data-one-password-account="work"]')).toBeNull();
  });
});

describe("references", () => {
  it("takes the default vault only for an item and a field", () => {
    expect(referencePrefix(WORK)).toBe("op://Dev/");
    expect(referencePrefix(HOME)).toBe("op://");
    expect(readReference(" op://item/field ", WORK)).toBe("op://Dev/item/field");
    expect(readReference("op://Other/item/field", WORK)).toBe("op://Other/item/field");
    for (const [value, account] of [["op://item/field", HOME], ["op://item/field", undefined], ["op://item", WORK], ["sk-canary", WORK]] as const) {
      expect(readReference(value, account), value).toBeNull();
    }
  });

  it("starts a reference in the add-secret dialog and keeps the full path", async () => {
    const inserted = vi.fn();
    await mount(<ComposerAddSecretDialog scopeKey="scope-op" onInsertText={inserted} />, new FakeOnePassword([WORK]));
    await press("Start with op://Dev/");
    const label = [...document.querySelectorAll("label")][0]?.textContent ?? "";
    fill(label, "op://item/field");
    fill([...document.querySelectorAll("label")][1]?.textContent ?? "", "TOKEN");
    act(() => find("form")?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })));
    await settle();
    expect(inserted).toHaveBeenCalledWith("[secret:TOKEN] ");
    expect(getIsolatedSecretChips("scope-op").map((chip) => readIsolatedSecret(chip.id))).toEqual(["op://Dev/item/field"]);
  });
});

describe("the digits of a machine check", () => {
  const check = (runId: string) => ({ runId, phoneName: "Jun's iPhone", code: "123456", expiresAt: Date.now() + 120_000 });

  it("appear without taking the focus and go when the check ends", async () => {
    const { fake } = await mount(
      <>
        <input id="typing" />
        <MachineCheckDialog />
      </>,
    );
    const typing = document.getElementById("typing")!;
    typing.focus();
    act(() => fake.showMachineCheck(check("run_1")));
    await settle();
    expect(find("[data-machine-check-code]")?.textContent).toBe("123 456");
    expect(find("[data-machine-check]")?.textContent).toContain("Jun's iPhone");
    expect(document.activeElement).toBe(typing);
    act(() => fake.endMachineCheck());
    await settle();
    expect(find("[data-machine-check]")).toBeNull();
  });

  it("go when their time is over", async () => {
    const { fake } = await mount(<MachineCheckDialog />);
    act(() => fake.showMachineCheck(check("run_1")));
    await settle();
    act(() => void vi.advanceTimersByTime(119_000));
    expect(find("[data-machine-check]")).not.toBeNull();
    act(() => void vi.advanceTimersByTime(1_001));
    expect(find("[data-machine-check]")).toBeNull();
  });

  it("end for the phone too when the person closes them, and the next check shows again", async () => {
    const { fake } = await mount(<MachineCheckDialog />);
    act(() => fake.showMachineCheck(check("run_1")));
    await settle();
    await press("Close");
    expect(fake.received.at(-1)).toMatchObject({ type: "machine_check", request: { op: "end", runId: "run_1" } });
    expect(find("[data-machine-check]")).toBeNull();
    act(() => fake.showMachineCheck(check("run_2")));
    await settle();
    expect(find("[data-machine-check]")).not.toBeNull();
  });
});
