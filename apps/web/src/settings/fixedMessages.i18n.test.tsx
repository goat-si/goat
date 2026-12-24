// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import type { MediaLibraryItem } from "@goat2/contracts-rs";
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { connectionLabel } from "../components/fleet/FleetGraph.tsx";
import { MachineConnectionStatus } from "../fleet/MachineConnection.tsx";
import { formatFleetErrorMessage } from "../fleet/fleetErrorFormat.ts";
import { validateThreadTitleInstructions } from "../generalSettingsHost.ts";
import { rescanGlobalSkillsFeed } from "../globalSkillsFeed.ts";
import { __setClientSettingsForTests, getClientSettings } from "../hooks/useSettings.ts";
import { englishWebText, loadWebLocale, setWebLocaleForTest, webT } from "../i18n/index.ts";
import ko from "../i18n/translations/ko.ts";
import { MediaInspector } from "../media-gen/MediaInspector.tsx";
import { readWelcomeSettings } from "../onboarding/welcomeSettings.ts";
import { SETTINGS_SECTION_LABELS } from "../components/settings/settingsSearch.ts";
import { upsertKeybindingRuleHostBacked } from "../keybindingsStore.ts";
import { formatExpiryDisplay } from "./AccountSignInSheet.tsx";
import { ActiveWebSessionsCard } from "./ActiveWebSessionsCard.tsx";
import { startConnectorOAuthLogin } from "./connectors/connectorsStore.ts";
import { FIXED_MESSAGE_KEYS } from "./fixedMessageReader.ts";
import { localizeFixedMessage } from "./fixedMessages.ts";
import { summarizeHistoryEntry } from "./memory/memoryViewModel.ts";
import { formatRoutineTimestamp } from "./routines/types.ts";
import { formatAllEnvironmentsToast, saveScopedHostSettings } from "./scopedHostSettings.ts";
import { formatSecretTimestamp } from "./secrets/types.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let host: HTMLDivElement;
let root: Root;
beforeEach(async () => {
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  setWebLocaleForTest(null);
});
async function shown(node: ReactNode): Promise<string> {
  await act(async () => root.render(node));
  return host.textContent ?? "";
}

describe("fixed messages of modules that keep English", () => {
  const src = join(dirname(fileURLToPath(import.meta.url)), "..");
  const sources = [
    "settings/scopedHostSettings.ts",
    "settings/settingsScope.tsx",
    "generalSnoozePrefs.ts",
    "keybindingsStore.ts",
    "onboarding/phoneSignKeyBindsStore.ts",
    "fleet/remoteMcpClient.ts",
    "fleet/fleetRuntimeClient.ts",
    "fleet/fleetControlClient.ts",
    "media-gen/api.ts",
    "themeFileImport.ts",
    "appearanceThemeImport.ts",
    "vscodeThemeImport.ts",
    "openVsxThemes.ts",
  ].map((file) => readFileSync(join(src, file), "utf8")).join("\n").replaceAll('\\"', '"').replaceAll(/\$\{[^}]*\}+/gu, "{}");

  it("has the exact English each module writes, so a changed sentence cannot lose its translation silently", () => {
    const written = (key: (typeof FIXED_MESSAGE_KEYS)[number]) => {
      const english = englishWebText(key).replaceAll(/\{[A-Za-z0-9_]+\}/gu, "{}");
      return sources.includes(english) || (english.startsWith("Extension manifest ") && sources.includes(english.replace("Extension manifest", "{}")));
    };
    expect(FIXED_MESSAGE_KEYS.filter((key) => !written(key))).toEqual([]);
  });

  it("translates them with their values, translates the reason inside a sentence, and leaves other text alone", () => {
    expect(localizeFixedMessage('Invalid keybinding shortcut "mod+".')).toBe(ko["providerSetup.keyInvalid"].replace("{shortcut}", "mod+"));
    expect(localizeFixedMessage("Reconnect Mac Studio to change its settings.")).toBe(ko["providerSetup.reconnectTo"].replace("{machine}", "Mac Studio"));
    expect(localizeFixedMessage("Could not save this setting on the host.")).toBe(ko["providerSetup.saveOnHostFailed"]);
    expect(localizeFixedMessage("Could not save on Studio: The host did not save this setting.")).toBe(
      ko["providerSetup.notSavedOn"].replace("{machine}", "Studio").replace("{reason}", ko["common.memoryScopedHostDidNotSave"]),
    );
    expect(localizeFixedMessage("Lost the connection to the host before it answered.")).toBe(ko["hostError.disconnected"]);
    expect(localizeFixedMessage("disk quota exceeded")).toBe("disk quota exceeded");
    for (const key of FIXED_MESSAGE_KEYS) expect(localizeFixedMessage(englishWebText(key), "en")).toBe(englishWebText(key));
  });

  it("reaches the settings feed, its toast and the fleet pages", async () => {
    const refused = { command: async () => ({ ok: false }) } as never;
    await expect(saveScopedHostSettings(refused, null, {})).resolves.toMatchObject({ error: ko["providerSetup.saveOnHostFailed"] });
    const scope = { scope: { kind: "all", label: "", machines: [], onlineMachines: [], localMachine: null } } as never;
    const toast = vi.fn();
    await saveScopedHostSettings(refused, scope, {}, toast);
    expect(toast).toHaveBeenCalledWith("warning", ko["common.generalToastNotSaved"], ko["providerSetup.connectEnvironment"]);
    expect(formatAllEnvironmentsToast(["A", "B"], [{ label: "C", message: "x" }])).toEqual({
      title: ko["providerSetup.savedOnSome"],
      description: ko["providerSetup.notSavedOn"].replace("{machine}", "C").replace("{reason}", "x") + "\n" + ko["providerSetup.savedOn"].replace("{machines}", "A, B"),
    });
    expect(formatFleetErrorMessage("Could not save routing settings")).toBe(ko["providerSetup.routingSaveFailed"]);
    expect(connectionLabel("Switched off", (text) => text, webT)).toBe(ko["fleet.status.switchedOff"]);
    expect(connectionLabel("Connected", () => "gt", webT)).toBe("gt");
    const invalid = await upsertKeybindingRuleHostBacked({ command: "sidebar.toggle", key: " " } as never);
    expect(invalid.ok ? "" : localizeFixedMessage(invalid.error)).toBe(ko["providerSetup.keyEmpty"]);
  });
});

it("answers a refused action in Korean from the general, skill, connector, memory and onboarding stores", async () => {
  expect(validateThreadTitleInstructions("x".repeat(5_000))).toMatchObject({ error: ko["providerSetup.titleInstructionsTooLong"].replace("{count}", "4096") });
  await expect(rescanGlobalSkillsFeed(null)).resolves.toMatchObject({ error: ko["appError.notConnected"] });
  await expect(startConnectorOAuthLogin("remote", "gmail")).resolves.toMatchObject({ message: ko["providerSetup.connectorsReadOnly"] });
  await expect(readWelcomeSettings({} as never)).resolves.toMatchObject({ error: ko["appError.clientSettingsMissing"] });
  expect(summarizeHistoryEntry({ content: "", revision: 3 } as never)).toBe(ko["providerSetup.revision"].replace("{number}", "3"));
  expect(SETTINGS_SECTION_LABELS["/settings/projects-git"]).toBe(ko["settings.section.projectsGit"]);
  expect(SETTINGS_SECTION_LABELS["/settings/security-system"]).toBe(ko["settings.section.securitySystem"]);
});

it("writes dates in the interface language and with the person's time format", async () => {
  const afternoon = new Date(2026, 0, 2, 15, 4).toISOString();
  expect(formatRoutineTimestamp(afternoon, "ko")).toContain("오후");
  const settings = __setClientSettingsForTests({ ...getClientSettings(), timestampFormat: "24-hour" });
  try {
    expect(formatRoutineTimestamp(afternoon, "ko")).toContain("15:04");
    expect(formatSecretTimestamp(afternoon, "ko")).toContain("15:04");
    expect(formatExpiryDisplay(afternoon, "ko")).toBe("15:04");
    const status = await shown(<MachineConnectionStatus status={{ enabled: true, link: { phase: "reconnecting", retryAt: afternoon } } as never} />);
    expect(status).toContain("15시 4분");
    const item: MediaLibraryItem = {
      id: "ml_a", kind: "image", operation: "generate_image", origin: "thread", provider: "google", model: "nano", prompt: "p",
      mimeType: "image/png", sizeBytes: 1, sha256: "x", createdAtMs: Date.parse(afternoon), saved: false, threadId: "t", attachmentId: "a",
      inputPath: "/data/ml_a.png", fileName: "ml_a.png",
    };
    const unused = () => undefined;
    const actions = { onToggleSaved: unused, onDelete: unused, onEdit: unused, onReuse: unused, onReference: unused };
    expect(await shown(<MediaInspector item={item} actions={actions} />)).toContain("15:04");
  } finally {
    settings[Symbol.dispose]();
  }
  expect(await shown(<ActiveWebSessionsCard />)).toContain(ko["settings.account.webSessionsTitle"]);
});
