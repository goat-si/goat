import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { SourceControlSettingsMain } from "../../settings/SourceControlSettingsPage.tsx";

const fixture = vi.hoisted(() => ({ save: vi.fn(async () => ({ ok: true })), all: false }));
vi.mock("../../host/HostProvider.tsx", () => {
  const client = {
    forgeProviders: async () => ({ ok: true, value: { forgeProviders: [{ kind: "github", label: "GitHub", executable: "gh", status: "available", version: null, installHint: "", detail: null, tokenDiagnostics: { kind: "classic", missingScopes: ["workflow"] }, auth: { status: "authenticated", account: "alice", host: "github.com", detail: null, accounts: [{ host: "github.com", account: "alice", active: true, authenticated: true }, { host: "github.com", account: "bob", active: false, authenticated: true }] } }] } }),
    // The page also mounts GithubAppSignInCard, which reads the GitHub App status on mount.
    forgeGithubApp: async () => ({ ok: true, value: { forgeGithubApp: { configured: false, unavailableReason: "GitHub App sign-in is not configured.", hosts: [] } } }),
  };
  return { useClient: () => client };
});
vi.mock("../../settings/scopedHostSettings.ts", () => ({ useScopedHostSettingsFeed: () => ({ liveSettings: { githubAccountChoices: { "other.example": "carol" }, newWorktreesStartFromOrigin: true }, setLiveSettings: () => {}, status: "live", unavailableReason: null, isRemoteScope: false, isAllEnvironments: fixture.all, targetLabel: "", scopeGeneration: 0, savePatch: fixture.save }) }));
vi.mock("../../settings/settingsScope.tsx", () => ({ SettingsScopeSentence: () => null }));

it("lists GitHub accounts and saves the chosen login", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const node = document.createElement("div"); document.body.append(node);
  const root = createRoot(node);
  try {
    await act(async () => { root.render(<SourceControlSettingsMain />); });
    const picker = node.querySelector<HTMLSelectElement>('[data-github-account-host="github.com"]')!;
    expect(Array.from(picker.options, (option) => option.value)).toEqual(["", "alice", "bob"]);
    await act(async () => { picker.value = "bob"; picker.dispatchEvent(new Event("change", { bubbles: true })); });
    expect(fixture.save).toHaveBeenCalledWith({ githubAccountChoicePatch: { "github.com": "bob" } });
  } finally { await act(async () => root.unmount()); node.remove(); }
});

it("does not offer a picker for all environments", async () => {
  fixture.all = true;
  const node = document.createElement("div"); document.body.append(node);
  const root = createRoot(node);
  try {
    await act(async () => { root.render(<SourceControlSettingsMain />); });
    expect(node.querySelector('[data-github-account-host]')).toBeNull();
  } finally { await act(async () => root.unmount()); node.remove(); fixture.all = false; }
});

it("shows GitHub token scope diagnostics", async () => {
  const node = document.createElement("div"); document.body.append(node);
  const root = createRoot(node);
  try {
    await act(async () => { root.render(<SourceControlSettingsMain />); });
    expect(node.querySelector("[data-github-token-diagnostics]")?.textContent).toContain("Scopes GOAT may need for GitHub features: workflow");
    await page.screenshot({ element: node.querySelector<HTMLElement>("[data-forge-providers-card]")!, path: "../../../../.vitest/gh36-token-diagnostics.png" });
  } finally { await act(async () => root.unmount()); node.remove(); }
});
