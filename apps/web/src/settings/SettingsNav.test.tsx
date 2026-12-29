// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  SETTINGS_ACCOUNT_PATH,
  SETTINGS_APPEARANCE_PATH,
  SETTINGS_BOTS_CHANNELS_PATH,
  SETTINGS_BROWSER_PATH,
  SETTINGS_COMPUTER_USE_PATH,
  SETTINGS_DEVICES_PATH,
  SETTINGS_FLEET_PATH,
  SETTINGS_GENERAL_PATH,
  SETTINGS_MACHINES_PATH,
  SETTINGS_MEMORY_PATH,
  SETTINGS_MEMORY_STORAGE_PATH,
  SETTINGS_PROJECTS_GIT_PATH,
  SETTINGS_ROUTINES_PATH,
  SETTINGS_SECRETS_PATH,
  SETTINGS_SECURITY_SYSTEM_PATH,
  SETTINGS_SNAP_SHOT_PATH,
  SETTINGS_SOURCE_CONTROL_PATH,
  SETTINGS_VOICE_PATH,
} from "./SettingsMode.tsx";
import { SETTINGS_GROUPS, SettingsNav, searchSettingsNav, settingsSection } from "./SettingsNav.tsx";
import { ChannelsSettingsMain } from "./ChannelsSettingsPage.tsx";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import koCatalog from "../i18n/translations/ko.ts";
import { useLocation } from "../npm-shims/tanstack-react-router.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

function render(node: ReturnType<typeof createElement>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

function setInputValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function keyDown(key: string) {
  return new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
}

beforeEach(() => {
  localStorage.clear();
  document.body.innerHTML = "";
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  localStorage.clear();
  setWebLocaleForTest(null);
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  vi.restoreAllMocks();
});

describe("SettingsNav 4-group · 13-page navigation & unified keyword search", () => {
  it("shows a neutral Memory review badge on Memory & Storage only when a proposal is pending", () => {
    const host = render(createElement(SettingsNav, {
      path: SETTINGS_GENERAL_PATH,
      onOpen: () => {},
      memoryReviewPending: true,
    }));
    const badge = host.querySelector<HTMLElement>(
      `[data-settings-section="${SETTINGS_MEMORY_STORAGE_PATH}"] [data-settings-memory-review]`,
    );
    expect(badge?.textContent).toBe("Review");
    expect(badge?.getAttribute("style") ?? "").not.toContain("danger");
  });

  it("finds individual settings for font, snooze, worktree, diff, sound, licenses, and memory", () => {
    expect(searchSettingsNav("font").some((i) => i.id === "interface-font" && i.path === SETTINGS_APPEARANCE_PATH)).toBe(true);
    expect(searchSettingsNav("snooze").some((i) => i.id === "general-snooze-options" && i.path === SETTINGS_GENERAL_PATH)).toBe(true);
    expect(searchSettingsNav("worktree").some((i) => i.id === "storage-worktrees")).toBe(true);
    expect(searchSettingsNav("diff").some((i) => i.id === "general-diff-layout")).toBe(true);
    expect(searchSettingsNav("sound").some((i) => i.path === SETTINGS_GENERAL_PATH && i.targetId === "notifications")).toBe(true);
    expect(searchSettingsNav("licenses").some((i) => i.id === "open-source-licenses" && i.path === SETTINGS_SECURITY_SYSTEM_PATH)).toBe(true);
    expect(searchSettingsNav("memory").some((i) => i.path === SETTINGS_MEMORY_STORAGE_PATH)).toBe(true);
  });

  it("supports ArrowDown / ArrowUp / Enter navigation in the sidebar search listbox and clears search on activate", () => {
    const onOpen = vi.fn();
    const host = render(createElement(SettingsNav, { path: SETTINGS_GENERAL_PATH, onOpen }));
    const input = host.querySelector<HTMLInputElement>('input[aria-label="Search settings"]')!;
    expect(input).not.toBeNull();

    act(() => {
      setInputValue(input, "font");
    });

    const options = Array.from(host.querySelectorAll<HTMLButtonElement>('[role="option"]'));
    expect(options.length).toBeGreaterThanOrEqual(4);
    expect(options[0]?.getAttribute("aria-selected")).toBe("true");
    expect(options[1]?.getAttribute("aria-selected")).toBe("false");

    act(() => {
      input.dispatchEvent(keyDown("ArrowDown"));
    });
    expect(options[0]?.getAttribute("aria-selected")).toBe("false");
    expect(options[1]?.getAttribute("aria-selected")).toBe("true");

    act(() => {
      input.dispatchEvent(keyDown("ArrowUp"));
    });
    expect(options[0]?.getAttribute("aria-selected")).toBe("true");

    act(() => {
      input.dispatchEvent(keyDown("ArrowUp"));
    });
    expect(options.at(-1)?.getAttribute("aria-selected")).toBe("true");

    const promptIndex = options.findIndex((btn) => btn.getAttribute("data-settings-search-result") === "prompt-font");
    expect(promptIndex).toBeGreaterThanOrEqual(0);
    act(() => {
      options[promptIndex]!.click();
    });
    expect(onOpen).toHaveBeenCalledWith(SETTINGS_APPEARANCE_PATH, "#prompt-font");
    expect(localStorage.getItem("goat:typography-advanced")).toBe("true");
    expect(input.value).toBe("");
  });

  it("shows empty status when no setting matches and keeps Memory & Storage and Snapshots live without Planned badges", () => {
    const onOpen = vi.fn();
    const host = render(createElement(SettingsNav, { path: SETTINGS_GENERAL_PATH, onOpen }));

    expect(settingsSection(SETTINGS_MEMORY_PATH)?.path).toBe(SETTINGS_MEMORY_STORAGE_PATH);
    expect(settingsSection(SETTINGS_SNAP_SHOT_PATH)?.path).toBe(SETTINGS_GENERAL_PATH);

    const memoryBtn = host.querySelector<HTMLButtonElement>(`[data-settings-section="${SETTINGS_MEMORY_STORAGE_PATH}"]`);
    expect(memoryBtn).not.toBeNull();
    expect(memoryBtn?.querySelector("[data-settings-planned]")).toBeNull();

    expect(searchSettingsNav("snapshot").some((i) => i.targetId === "snapshots")).toBe(true);
    expect(searchSettingsNav("screenshot").some((i) => i.targetId === "snapshots")).toBe(true);

    const input = host.querySelector<HTMLInputElement>('input[aria-label="Search settings"]')!;
    act(() => {
      setInputValue(input, "zzznonexistentsetting999");
    });
    expect(host.querySelector('[role="status"]')?.textContent).toBe("No setting matches.");
  });

  it("groups Controls (Computer use, Browser, Phone & Devices, Vault & Secrets), Workspace, and System cleanly and indexes cross-domain keywords", () => {
    const onOpen = vi.fn();
    const host = render(createElement(SettingsNav, { path: SETTINGS_GENERAL_PATH, onOpen }));

    const controlsGroup = SETTINGS_GROUPS.find((g) => g.label === "Controls");
    expect(controlsGroup?.sections.map((s) => s.path)).toEqual([
      SETTINGS_COMPUTER_USE_PATH,
      SETTINGS_BROWSER_PATH,
      SETTINGS_DEVICES_PATH,
      SETTINGS_SECRETS_PATH,
    ]);
    const systemGroup = SETTINGS_GROUPS.find((g) => g.label === "System");
    expect(systemGroup?.sections.map((s) => s.path)).toContain(SETTINGS_FLEET_PATH);
    expect(systemGroup?.sections.map((s) => s.path)).toContain(SETTINGS_MACHINES_PATH);
    expect(systemGroup?.sections.map((s) => s.path)).toContain(SETTINGS_SECURITY_SYSTEM_PATH);
    expect(host.querySelector("[data-settings-jump]")).toBeNull();

    expect(settingsSection(SETTINGS_SOURCE_CONTROL_PATH)?.path).toBe(SETTINGS_PROJECTS_GIT_PATH);
    expect(settingsSection(SETTINGS_BOTS_CHANNELS_PATH)?.live).toBe(true);
    expect(settingsSection(SETTINGS_FLEET_PATH)?.path).toBe(SETTINGS_FLEET_PATH);
    expect(settingsSection(SETTINGS_MACHINES_PATH)?.path).toBe(SETTINGS_MACHINES_PATH);
    expect(settingsSection(SETTINGS_DEVICES_PATH)?.path).toBe(SETTINGS_DEVICES_PATH);

    const pgBtn = host.querySelector<HTMLButtonElement>(`[data-settings-section="${SETTINGS_PROJECTS_GIT_PATH}"]`);
    expect(pgBtn).not.toBeNull();
    const bcBtn = host.querySelector<HTMLButtonElement>(`[data-settings-section="${SETTINGS_BOTS_CHANNELS_PATH}"]`);
    expect(bcBtn).not.toBeNull();
    const fleetBtn = host.querySelector<HTMLButtonElement>(`[data-settings-section="${SETTINGS_FLEET_PATH}"]`);
    expect(fleetBtn).not.toBeNull();
    const machinesBtn = host.querySelector<HTMLButtonElement>(`[data-settings-section="${SETTINGS_MACHINES_PATH}"]`);
    expect(machinesBtn).not.toBeNull();
    const devicesBtn = host.querySelector<HTMLButtonElement>(`[data-settings-section="${SETTINGS_DEVICES_PATH}"]`);
    expect(devicesBtn).not.toBeNull();

    expect(searchSettingsNav("source control").some((i) => i.path === SETTINGS_PROJECTS_GIT_PATH || i.path === SETTINGS_SOURCE_CONTROL_PATH)).toBe(true);
    expect(searchSettingsNav("github").some((i) => i.path === SETTINGS_PROJECTS_GIT_PATH || i.path === SETTINGS_SOURCE_CONTROL_PATH)).toBe(true);
    expect(searchSettingsNav("slack").some((i) => i.path === SETTINGS_BOTS_CHANNELS_PATH)).toBe(true);
    expect(searchSettingsNav("telegram").some((i) => i.path === SETTINGS_BOTS_CHANNELS_PATH)).toBe(true);
    expect(searchSettingsNav("discord").some((i) => i.path === SETTINGS_BOTS_CHANNELS_PATH)).toBe(true);
    expect(searchSettingsNav("fleet").some((i) => i.id === "page-fleet" && i.path === SETTINGS_FLEET_PATH)).toBe(true);
    expect(searchSettingsNav("tailscale").some((i) => i.id === "fleet-routing" && i.path === SETTINGS_FLEET_PATH)).toBe(true);
    expect(searchSettingsNav("relay").some((i) => i.id === "machines-relay")).toBe(true);
    expect(searchSettingsNav("voters").some((i) => i.id === "machines-home")).toBe(true);

    act(() => {
      pgBtn?.click();
      bcBtn?.click();
      fleetBtn?.click();
      machinesBtn?.click();
      devicesBtn?.click();
    });
    expect(onOpen).toHaveBeenCalledWith(SETTINGS_PROJECTS_GIT_PATH);
    expect(onOpen).toHaveBeenCalledWith(SETTINGS_BOTS_CHANNELS_PATH);
    expect(onOpen).toHaveBeenCalledWith(SETTINGS_FLEET_PATH);
    expect(onOpen).toHaveBeenCalledWith(SETTINGS_MACHINES_PATH);
    expect(onOpen).toHaveBeenCalledWith(SETTINGS_DEVICES_PATH);
  });

  it("includes live Account nav section in App and indexes account and sign-in search keywords", () => {
    const onOpen = vi.fn();
    const host = render(createElement(SettingsNav, { path: SETTINGS_GENERAL_PATH, onOpen }));

    expect(settingsSection(SETTINGS_ACCOUNT_PATH)?.live).toBe(true);

    const accountBtn = host.querySelector<HTMLButtonElement>(`[data-settings-section="${SETTINGS_ACCOUNT_PATH}"]`);
    expect(accountBtn).not.toBeNull();
    expect(accountBtn?.querySelector("[data-settings-planned]")).toBeNull();

    expect(searchSettingsNav("account").some((i) => i.path === SETTINGS_ACCOUNT_PATH)).toBe(true);
    expect(searchSettingsNav("sign in").some((i) => i.path === SETTINGS_ACCOUNT_PATH)).toBe(true);

    act(() => {
      accountBtn?.click();
    });
    expect(onOpen).toHaveBeenCalledWith(SETTINGS_ACCOUNT_PATH);
  });

  it("renders ChannelsSettingsMain: Slack asks for a host connection, Telegram and Discord stay read-only", () => {
    const host = render(createElement(ChannelsSettingsMain));
    expect(host.querySelector('[data-channel-card="slack"]')).not.toBeNull();
    expect(host.querySelector('[data-channel-card="telegram"]')).not.toBeNull();
    expect(host.querySelector('[data-channel-card="discord"]')).not.toBeNull();
    expect(host.querySelector('[data-channel-note="slack"]')?.textContent).toBe("Connect to the host to set up Slack.");
    expect(host.textContent).toContain("Not connected · Host connector not available yet");
    expect(host.querySelectorAll('button[role="switch"]').length).toBe(0);
  });

  it("mounts Vault & Secrets in Controls and Security & System in System and indexes secrets, browser, routines, and voice in KO and EN", async () => {
    const onOpen = vi.fn();
    const host = render(createElement(SettingsNav, { path: SETTINGS_GENERAL_PATH, onOpen }));

    expect(settingsSection(SETTINGS_SECRETS_PATH)?.path).toBe(SETTINGS_SECRETS_PATH);
    expect(settingsSection(SETTINGS_BROWSER_PATH)?.path).toBe(SETTINGS_BROWSER_PATH);
    expect(settingsSection(SETTINGS_VOICE_PATH)?.path).toBe(SETTINGS_GENERAL_PATH);

    const secBtn = host.querySelector<HTMLButtonElement>(`[data-settings-section="${SETTINGS_SECURITY_SYSTEM_PATH}"]`);
    expect(secBtn).not.toBeNull();

    expect(searchSettingsNav("secrets").some((i) => i.path === SETTINGS_SECRETS_PATH)).toBe(true);
    expect(searchSettingsNav("vault").some((i) => i.path === SETTINGS_SECRETS_PATH)).toBe(true);
    expect(searchSettingsNav("chrome extension").some((i) => i.path === SETTINGS_BROWSER_PATH)).toBe(true);
    expect(searchSettingsNav("routines").some((i) => i.path === SETTINGS_ROUTINES_PATH)).toBe(true);
    expect(searchSettingsNav("voice").some((i) => i.targetId === "voice" || i.path === SETTINGS_VOICE_PATH)).toBe(true);
    expect(searchSettingsNav("dictation").some((i) => i.targetId === "voice" || i.path === SETTINGS_VOICE_PATH)).toBe(true);

    act(() => {
      secBtn?.click();
    });
    expect(onOpen).toHaveBeenCalledWith(SETTINGS_SECURITY_SYSTEM_PATH);

    await loadWebLocale("ko");
    act(() => {
      setWebLocaleForTest("ko");
    });
    expect(host.textContent).toContain(koCatalog["settings.group.app"]);
    expect(host.textContent).toContain(koCatalog["settings.group.controls"]);
    expect(host.textContent).toContain(koCatalog["settings.group.workspace"]);
    expect(host.textContent).toContain(koCatalog["settings.section.browser"]);
    expect(host.textContent).toContain(koCatalog["settings.section.vaultSecrets"]);
    expect(host.textContent).toContain(koCatalog["settings.section.securitySystem"]);
    expect(host.textContent).toContain(koCatalog["settings.section.fleet"]);
    expect(host.textContent).toContain(koCatalog["settings.section.machines"]);
    expect(host.textContent).toContain(koCatalog["settings.section.phoneDevices"]);
  });

  it("focuses settings search on Cmd/Ctrl+K, offers quick-topic chips on empty results, and finds Korean synonym queries", async () => {
    const onOpen = vi.fn();
    await loadWebLocale("ko");
    setWebLocaleForTest("ko");
    const host = render(createElement(SettingsNav, { path: SETTINGS_GENERAL_PATH, onOpen }));
    const input = host.querySelector<HTMLInputElement>('input[role="combobox"]')!;

    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "k", metaKey: true, bubbles: true, cancelable: true }));
    });
    expect(document.activeElement).toBe(input);

    // Empty query shows helpful quick-topic chips and clicking one runs a live search.
    act(() => {
      setInputValue(input, "zzznonexistent999");
    });
    const chips = Array.from(host.querySelectorAll<HTMLButtonElement>("[data-settings-quick-chip]"));
    expect(chips.length).toBe(4);
    act(() => {
      chips[3]!.click();
    });
    expect(host.querySelector('[data-settings-search-result="page-secrets"]')).not.toBeNull();

    // Korean synonym query ("크롬 확장") jumps straight to /settings/browser#chrome-extension-bridge.
    act(() => {
      setInputValue(input, "크롬 확장");
    });
    const extOption = host.querySelector<HTMLButtonElement>('[data-settings-search-result="browser-chrome-extension"]');
    expect(extOption).not.toBeNull();
    act(() => {
      extOption!.click();
    });
    expect(onOpen).toHaveBeenCalledWith(SETTINGS_BROWSER_PATH, "#chrome-extension-bridge");
  });

  it("preserves scopeMachine in the V1 location bridge when opening a search result", () => {
    const onOpen = vi.fn();
    let capturedLocation: { pathname: string; hash: string; search: Record<string, unknown> } | null = null;
    function LocationProbe() {
      const loc = useLocation();
      capturedLocation = { pathname: loc.pathname, hash: loc.hash, search: loc.search };
      return null;
    }
    const host = render(
      createElement(
        "div",
        null,
        createElement(LocationProbe),
        createElement(SettingsNav, {
          path: SETTINGS_GENERAL_PATH,
          onOpen,
          currentSearch: { scopeMachine: "node-mac-b" },
        }),
      ),
    );
    const input = host.querySelector<HTMLInputElement>('input[role="combobox"]')!;
    act(() => {
      setInputValue(input, "chrome extension");
    });
    const option = host.querySelector<HTMLButtonElement>('[data-settings-search-result="browser-chrome-extension"]')!;
    expect(option).not.toBeNull();
    act(() => {
      option.click();
    });
    expect(onOpen).toHaveBeenCalledWith(SETTINGS_BROWSER_PATH, "#chrome-extension-bridge");
    expect(capturedLocation).toEqual({
      pathname: SETTINGS_BROWSER_PATH,
      hash: "#chrome-extension-bridge",
      search: { scopeMachine: "node-mac-b" },
    });
  });

  it("renders localized search result titles and section subtitles in Korean", async () => {
    await loadWebLocale("ko");
    setWebLocaleForTest("ko");
    const host = render(createElement(SettingsNav, { path: SETTINGS_GENERAL_PATH, onOpen: () => {} }));
    const input = host.querySelector<HTMLInputElement>('input[role="combobox"]')!;
    act(() => {
      setInputValue(input, "font");
    });

    const interfaceResult = host.querySelector<HTMLElement>('[data-settings-search-result="interface-font"]');
    expect(interfaceResult).not.toBeNull();
    expect(interfaceResult?.textContent).toContain(koCatalog["settings.search.interfaceFont.title"]);
    expect(interfaceResult?.textContent).toContain(koCatalog["settings.section.appearance"]);
    expect(interfaceResult?.textContent).toContain(koCatalog["settings.search.typography.section"]);
  });

  it("respects open Base UI popups and ModelChip popovers in capture Escape, Cmd+K, and / guards (PR-033)", () => {
    const onReturn = vi.fn();
    const host = render(
      createElement(SettingsNav, {
        path: SETTINGS_GENERAL_PATH,
        onOpen: () => {},
        returnControl: { label: "Back", onReturn },
      }),
    );
    const searchInput = host.querySelector<HTMLInputElement>('input[aria-label="Search settings"]')!;
    expect(searchInput).not.toBeNull();

    for (const popupHtml of [
      '<div data-slot="select-popup"><button id="opt">Option</button></div>',
      '<div data-slot="popover-popup"><button id="opt">Action</button></div>',
      '<div data-slot="combobox-popup"><button id="opt">Item</button></div>',
      '<div data-model-chip-popup=""><button id="opt">Model</button></div>',
    ]) {
      const wrap = document.createElement("div");
      wrap.innerHTML = popupHtml;
      document.body.appendChild(wrap);
      const opt = wrap.querySelector<HTMLButtonElement>("#opt")!;
      opt.focus();

      const escEvt = keyDown("Escape");
      const cmdKEvt = new KeyboardEvent("keydown", { key: "k", metaKey: true, bubbles: true, cancelable: true });
      const slashEvt = keyDown("/");
      act(() => {
        opt.dispatchEvent(escEvt);
        opt.dispatchEvent(cmdKEvt);
        opt.dispatchEvent(slashEvt);
      });

      expect(onReturn).not.toHaveBeenCalled();
      expect(escEvt.defaultPrevented).toBe(false);
      expect(cmdKEvt.defaultPrevented).toBe(false);
      expect(slashEvt.defaultPrevented).toBe(false);
      expect(document.activeElement).toBe(opt);
      wrap.remove();
    }

    // Once popups close (even if a non-blocking toast dialog is present), Escape returns cleanly.
    const toast = document.createElement("div");
    toast.setAttribute("data-slot", "toast-popup");
    toast.setAttribute("role", "dialog");
    document.body.appendChild(toast);
    const escReturn = keyDown("Escape");
    act(() => {
      document.body.dispatchEvent(escReturn);
    });
    expect(onReturn).toHaveBeenCalledTimes(1);
    expect(escReturn.defaultPrevented).toBe(true);
    toast.remove();
  });

  it("highlights matching query text with <mark data-settings-search-mark> and yields Escape to [data-settings-escape-owner='true']", () => {
    const onReturn = vi.fn();
    const host = render(
      createElement(SettingsNav, {
        path: SETTINGS_GENERAL_PATH,
        onOpen: () => {},
        returnControl: { label: "Back", onReturn },
      }),
    );

    const input = host.querySelector<HTMLInputElement>('input[aria-label="Search settings"]')!;
    act(() => {
      setInputValue(input, "font");
    });
    const marks = Array.from(host.querySelectorAll<HTMLElement>("[data-settings-search-mark]"));
    expect(marks.length).toBeGreaterThan(0);
    expect(marks.some((m) => m.textContent?.toLowerCase() === "font")).toBe(true);

    // Clear search so Escape reaches the return handler unless owned by an inline banner.
    act(() => {
      setInputValue(input, "");
    });
    const ownerWrap = document.createElement("div");
    ownerWrap.setAttribute("data-settings-escape-owner", "true");
    ownerWrap.innerHTML = '<button id="diag-btn">Details</button>';
    document.body.appendChild(ownerWrap);
    const diagBtn = ownerWrap.querySelector<HTMLButtonElement>("#diag-btn")!;
    diagBtn.focus();

    const ownedEsc = keyDown("Escape");
    act(() => {
      diagBtn.dispatchEvent(ownedEsc);
    });
    expect(onReturn).not.toHaveBeenCalled();
    expect(ownedEsc.defaultPrevented).toBe(false);

    // Search shortcuts (Cmd/Ctrl+K) still work while focus is inside a dismissible diagnostics banner.
    const ownedCmdK = new KeyboardEvent("keydown", { key: "k", metaKey: true, bubbles: true, cancelable: true });
    act(() => {
      diagBtn.dispatchEvent(ownedCmdK);
    });
    expect(ownedCmdK.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(input);
    ownerWrap.remove();
  });

  it("guards bare Escape with confirmation when an unsaved Channel/Bot draft is mounted (#12)", async () => {
    const onReturn = vi.fn();
    const confirmSpy = vi.spyOn(window, "confirm").mockReturnValueOnce(false).mockReturnValueOnce(true);
    render(
      createElement(SettingsNav, {
        path: SETTINGS_BOTS_CHANNELS_PATH,
        onOpen: () => {},
        returnControl: { label: "Threads", onReturn },
      }),
    );

    const dirtyForm = document.createElement("div");
    dirtyForm.setAttribute("data-settings-unsaved-draft", "true");
    document.body.appendChild(dirtyForm);
    try {
      // First Escape: user cancels confirmation -> stays in Settings, draft preserved.
      const firstEsc = keyDown("Escape");
      await act(async () => {
        document.body.dispatchEvent(firstEsc);
        await Promise.resolve();
      });
      expect(firstEsc.defaultPrevented).toBe(true);
      expect(confirmSpy).toHaveBeenCalledTimes(1);
      expect(onReturn).not.toHaveBeenCalled();

      // Second Escape: user confirms leaving -> calls onReturn.
      const secondEsc = keyDown("Escape");
      await act(async () => {
        document.body.dispatchEvent(secondEsc);
        await Promise.resolve();
      });
      expect(confirmSpy).toHaveBeenCalledTimes(2);
      expect(onReturn).toHaveBeenCalledTimes(1);
    } finally {
      dirtyForm.remove();
    }
  });
});
