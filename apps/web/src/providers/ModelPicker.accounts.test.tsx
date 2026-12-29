// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { accountsTestHost, click } from "./__tests__/accountsTestHost.tsx";
import { ModelPicker } from "./ModelPickerPanel.tsx";
import type { Selection } from "./defaultSelection.ts";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const AT = "2026-12-22T00:00:00.000Z";
let host: ReturnType<typeof accountsTestHost>;
beforeEach(() => { host = accountsTestHost(); });
afterEach(() => { host.unmount(); });

const $ = (selector: string) => document.querySelector<HTMLElement>(selector);
function show(selection: Selection, entries: ServerProviderEntry[] = demoProviderEntries(AT), extra: { remote?: boolean; machine?: { nodeId: string; name: string } } = {}) {
  const onPick = vi.fn();
  host.render(<ModelPicker entries={entries} selection={selection} width={420} accountScope="thread" onPick={onPick} onClose={vi.fn()} {...extra} />);
  return onPick;
}
const PERSONAL: Selection = { instanceId: "codex", model: "gpt-6.1-sol" };
const WORK: Selection = { instanceId: "codex-2", model: "gpt-6.1-sol" };

describe("model picker accounts", () => {
  it("moves only this thread when a row is clicked, with no dialog and no settings write", async () => {
    const onPick = show(PERSONAL);
    await click($("[data-account-pill]"));
    await click($('[data-account-menu-row="codex-2"] [role="menuitemradio"]'));
    expect(onPick).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ instanceId: "codex-2", model: "gpt-6.1-sol" }));
    expect(host.updateSettings).not.toHaveBeenCalled();
    expect($("[data-account-menu]")).toBeNull();
    expect($('[role="alertdialog"]')).toBeNull();
  });

  it("sets the provider default in one click and does not move the thread", async () => {
    const onPick = show(PERSONAL);
    await click($("[data-account-pill]"));
    expect($('[data-account-menu-row="codex"] [data-account-set-default]')).toBeNull();
    await click($('[data-account-menu-row="codex-2"] [data-account-set-default]'));
    expect(host.updateSettings).toHaveBeenCalledTimes(1);
    expect(host.updateSettings.mock.calls[0]?.[0].providerOrder?.slice(0, 2)).toEqual(["codex-2", "codex"]);
    expect(onPick).not.toHaveBeenCalled();
  });

  it("offers no default for an API key account or for another machine's accounts", async () => {
    const entries = demoProviderEntries(AT).map((e) => (e.instanceId === "codex-2" ? { ...e, probe: { ...e.probe, auth: { ...e.probe.auth, type: "apiKey" } } } : e));
    show(PERSONAL, entries);
    await click($("[data-account-pill]"));
    expect($("[data-account-menu] [data-account-set-default]")).toBeNull();
    host.unmount();
    host = accountsTestHost();
    show(PERSONAL, undefined, { remote: true });
    await click($("[data-account-pill]"));
    expect($('[data-account-menu-row="codex-2"]')).not.toBeNull();
    expect($("[data-account-menu] [data-account-set-default]")).toBeNull();
    // A page scoped to another machine passes that machine and no "remote": its accounts must never land in this one's order.
    host.unmount();
    host = accountsTestHost();
    show(WORK, undefined, { machine: { nodeId: "studio-node", name: "Mac Studio" } });
    expect($("[data-account-save-default]")).toBeNull();
    await click($("[data-account-pill]"));
    expect($("[data-account-menu] [data-account-set-default]")).toBeNull();
  });
});
