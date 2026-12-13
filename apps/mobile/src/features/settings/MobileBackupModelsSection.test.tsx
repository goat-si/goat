// S5c-C2 (PRD v3 §2.4 B1) on the phone: Settings > GOAT Bot > Backup models. Ask before switching by default, at most
// four, another provider only after the person agrees (consent bot_fallback from the bot's provider), and nothing about
// backups sent to a host without the bot model policy. Red-first: written before the section existed.
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, expect, it, vi } from "vite-plus/test";

const state = vi.hoisted(() => ({
  backups: null as null | { supported: boolean; botSelection: { instanceId: string; model: string } | null; approvedFallbacks: ReadonlyArray<unknown> },
  save: vi.fn(async (_list: ReadonlyArray<unknown>) => ({ ok: true })),
  alerts: [] as Array<{ title: string; message: string; buttons: Array<{ text: string; onPress?: () => void }> }>,
}));
vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  Text: (p: { children?: ReactNode; accessibilityRole?: string }) => <span role={p.accessibilityRole}>{p.children}</span>,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (p: { children?: ReactNode; accessibilityRole?: string }) => <span role={p.accessibilityRole}>{p.children}</span>,
}));
vi.mock("../../components/ui/Dialog", () => ({
  alert: (title: string, message: string, buttons: Array<{ text: string; onPress?: () => void }>) =>
    state.alerts.push({ title, message, buttons }),
}));
vi.mock("./components/SettingsSection", () => ({
  SettingsSection: (p: { title?: string; footer?: string; children?: ReactNode }) => (
    <section aria-label={p.title}>
      {p.children}
      {p.footer ? <p>{p.footer}</p> : null}
    </section>
  ),
}));
vi.mock("./components/SettingsMotion", () => ({
  SettingsDisclosure: (p: {
    label?: string;
    detail?: string;
    expanded: boolean;
    disabled?: boolean;
    onToggle: () => void;
    children?: ReactNode;
  }) => (
    <div>
      <button data-row={p.label} disabled={p.disabled} onClick={p.onToggle}>
        {p.label}
        {p.detail ? " · " + p.detail : ""}
      </button>
      {p.expanded ? p.children : null}
    </div>
  ),
}));
vi.mock("./components/SettingsRow", () => ({
  SettingsRow: (p: { label: string; value?: string; disabled?: boolean; onPress?: () => void }) => (
    <button data-row={p.label} disabled={p.disabled} onClick={p.onPress}>{p.label}{p.value ? " — " + p.value : ""}</button>
  ),
}));
vi.mock("./components/SettingsChoiceRow", () => ({
  SettingsChoiceRow: (p: { label: string; description?: string; disabled?: boolean; onPress: () => void }) => (
    <button data-choice={p.label} disabled={p.disabled} onClick={p.onPress}>{p.label} {p.description}</button>
  ),
}));
vi.mock("../goat-bot/useMobileBotModelPolicy", () => ({
  useMobileBotBackups: () => ({ loaded: state.backups !== null, backups: state.backups, save: state.save }),
}));

import { MobileBackupModelsSection } from "./MobileBackupModelsSection";

const CHOICES = [
  { key: "codex:gpt-6.1-sol", label: "GPT-6.1 Sol", providerLabel: "Codex", instanceId: "codex", model: "gpt-6.1-sol" },
  { key: "codex:gpt-6.1-terra", label: "GPT-6.1 Terra", providerLabel: "Codex", instanceId: "codex", model: "gpt-6.1-terra" },
  { key: "codex:gpt-6.1-luna", label: "GPT-6.1 Luna", providerLabel: "Codex", instanceId: "codex", model: "gpt-6.1-luna" },
  { key: "codex:gpt-6.1-mini", label: "GPT-6.1 Mini", providerLabel: "Codex", instanceId: "codex", model: "gpt-6.1-mini" },
  { key: "codex:gpt-6.1-nano", label: "GPT-6.1 Nano", providerLabel: "Codex", instanceId: "codex", model: "gpt-6.1-nano" },
  { key: "claude:opus", label: "Claude Opus 5.5", providerLabel: "Claude", instanceId: "claudeAgent", model: "claude-opus-5-5" },
];
const OWN = { instanceId: "codex", model: "gpt-6.1-sol" };

async function mount() {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  await act(async () => root.render(
    <MobileBackupModelsSection environmentId={"env" as never} botId="main" botName="GOAT Bot" botSelection={OWN} choices={CHOICES} allowed />,
  ));
  return { host, unmount: async () => { await act(async () => root.unmount()); host.remove(); } };
}
const row = (host: HTMLElement, label: string) => host.querySelector<HTMLButtonElement>(`[data-row="${label}"]`);
const choice = (host: HTMLElement, label: string) => host.querySelector<HTMLButtonElement>(`[data-choice="${label}"]`);

beforeEach(() => {
  state.backups = { supported: true, botSelection: OWN, approvedFallbacks: [] };
  state.save.mockClear();
  state.alerts = [];
});

it("without the host's bot model policy: Ask before switching, no Add, and nothing is saved", async () => {
  state.backups = { supported: false, botSelection: OWN, approvedFallbacks: [] };
  const { host, unmount } = await mount();
  try {
    expect(row(host, "Ask before switching")).not.toBeNull();
    expect(row(host, "Add a backup model")).toBeNull();
    expect(host.textContent).toContain("This host can't keep backup models");
    expect(state.save).not.toHaveBeenCalled();
  } finally {
    await unmount();
  }
});

it("adds a same-provider backup with no consent and never offers the bot's own model", async () => {
  const { host, unmount } = await mount();
  try {
    expect(row(host, "Ask before switching")).not.toBeNull();
    await act(async () => row(host, "Add a backup model")?.click());
    expect(choice(host, "GPT-6.1 Sol")).toBeNull();
    await act(async () => choice(host, "GPT-6.1 Terra")?.click());
    expect(state.save).toHaveBeenCalledWith([{ selection: { instanceId: "codex", model: "gpt-6.1-terra" } }]);
    expect(state.alerts).toEqual([]);
  } finally {
    await unmount();
  }
});

it("another provider asks first and records bot_fallback consent from the bot's provider", async () => {
  const { host, unmount } = await mount();
  try {
    await act(async () => row(host, "Add a backup model")?.click());
    await act(async () => choice(host, "Claude Opus 5.5")?.click());
    expect(state.save).not.toHaveBeenCalled();
    expect(state.alerts).toHaveLength(1);
    expect(state.alerts[0]?.message).toContain("data terms");
    expect(state.alerts[0]?.message).toContain("doesn't run a reply on another provider yet");
    await act(async () => state.alerts[0]?.buttons.find((b) => b.text === "Allow Claude")?.onPress?.());
    const saved = state.save.mock.calls[0]?.[0] as Array<{ selection: unknown; consent: { fromProvider: string; scope: string; consentedAt: string; selection: unknown } }>;
    expect(saved[0]?.selection).toEqual({ instanceId: "claudeAgent", model: "claude-opus-5-5" });
    expect(saved[0]?.consent).toMatchObject({ fromProvider: "codex", scope: "bot_fallback", selection: { instanceId: "claudeAgent", model: "claude-opus-5-5" } });
    expect(Number.isNaN(Date.parse(saved[0]?.consent.consentedAt ?? ""))).toBe(false);
  } finally {
    await unmount();
  }
});

it("stops at four and removes one with the rest kept in order", async () => {
  const four = ["gpt-6.1-terra", "gpt-6.1-luna", "gpt-6.1-mini", "gpt-6.1-nano"].map((model) => ({ selection: { instanceId: "codex", model } }));
  state.backups = { supported: true, botSelection: OWN, approvedFallbacks: four };
  const { host, unmount } = await mount();
  try {
    expect(row(host, "Add a backup model")?.disabled).toBe(true);
    expect(row(host, "Add a backup model")?.textContent).toContain("Up to 4");
    await act(async () => row(host, "2. GPT-6.1 Luna")?.click());
    expect(state.save).toHaveBeenCalledWith([four[0], four[2], four[3]]);
  } finally {
    await unmount();
  }
});
