// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { HostProvider } from "../../host/HostProvider.tsx";
import { HostClient } from "../../host/client.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import { demoWorld } from "../../host/demoWorld.ts";
import { memoryStorage } from "../../host/outbox.ts";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { DEFAULT_PROACTIVE_BOT_SETTINGS } from "@goat2/client";
import { ProactiveBotCard } from "./ProactiveBotCard.tsx";
import { addChannels, ProactiveChannelList } from "./ProactiveChannelList.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
const origRAF = globalThis.requestAnimationFrame;
const origCAF = globalThis.cancelAnimationFrame;
const FIXED_NOW = new Date("2026-12-12T08:30:00.000Z");

async function flush(times = 6) {
  await act(async () => {
    for (let i = 0; i < times; i++) {
      // discipline-allow: test-fixed-sleep 0ms macrotask turn flush for FakeHost + React act()
      await new Promise((r) => setTimeout(r, 0));
    }
  });
}

function setInputValue(el: HTMLInputElement, value: string) {
  Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")?.set?.call(el, value);
  el.dispatchEvent(new Event("input", { bubbles: true }));
}

function mountSettingsCard() {
  const fake = new FakeHost(demoWorld(), {
    connect: "open",
    latency: 0,
    now: () => FIXED_NOW.toISOString(),
  });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => {
    root.render(
      <HostProvider value={{ client, now: () => FIXED_NOW, desktop: false, build: null }}>
        <ProactiveBotCard editable={true} />
      </HostProvider>,
    );
  });
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return { fake, client, host };
}

function buttonByText(root: ParentNode, label: string): HTMLButtonElement | null {
  return (
    [...root.querySelectorAll<HTMLButtonElement>("button")].find(
      (b) => (b.getAttribute("aria-label") ?? b.textContent?.trim()) === label,
    ) ?? null
  );
}

beforeEach(() => {
  setWebLocaleForTest("en");
  globalThis.requestAnimationFrame = ((cb: FrameRequestCallback) =>
    // discipline-allow: test-fixed-sleep 0ms jsdom requestAnimationFrame polyfill
    setTimeout(() => cb(FIXED_NOW.getTime()), 0)) as unknown as typeof requestAnimationFrame;
  globalThis.cancelAnimationFrame = ((id: number) =>
    clearTimeout(id)) as unknown as typeof cancelAnimationFrame;
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  globalThis.requestAnimationFrame = origRAF;
  globalThis.cancelAnimationFrame = origCAF;
  setWebLocaleForTest(null);
});

describe("ProactiveBotCard", () => {
  it("says near the top that the person can just tell the main bot", async () => {
    const { host } = mountSettingsCard();
    await flush();
    const note = host.querySelector("[data-proactive-talk-note]");
    expect(note?.textContent).toBe("You can also just tell your main bot, for example to pause for 4 hours, move the morning briefing to 9, or watch another channel.");
    expect(note!.compareDocumentPosition(host.querySelector("[data-proactive-status-header]")!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("explains the default briefing window only while the time is the default", async () => {
    const { fake, client, host } = mountSettingsCard();
    await flush();
    const note = () => host.querySelector("[data-proactive-time-note]");
    const input = host.querySelector<HTMLInputElement>("[data-proactive-time-input]")!;
    expect(note()?.textContent).toBe("Sent between 08:30 and 08:45, at a different time each day.");
    expect(input.getAttribute("aria-describedby")).toBe(note()?.id);
    await act(async () => {
      await client.updateSettings({ proactiveBot: { ...fake.settingsSnapshot().proactiveBot!, morningBriefingTime: "09:00" } });
    });
    await flush();
    expect(note()).toBeNull();
    expect(input.hasAttribute("aria-describedby")).toBe(false);
  });

  it("toggles master switch, proactivity level, weekdays, pause/resume, and channel allowlists", async () => {
    const { fake, host } = mountSettingsCard();
    await flush();

    const enableSwitch = host.querySelector<HTMLButtonElement>(
      'button[role="switch"][aria-label="Enable proactive briefings"]',
    );
    // On by default. Off disables everything under the master switch.
    expect(enableSwitch?.getAttribute("aria-checked")).toBe("true");
    act(() => {
      enableSwitch?.click();
    });
    await flush();
    expect(fake.settingsSnapshot().proactiveBot?.enabled).toBe(false);
    expect(host.querySelector("[data-proactive-status-header]")?.getAttribute("data-proactive-status-header")).toBe("off");
    for (const selector of [
      '[data-proactive-level="balanced"]',
      '[data-proactive-weekday="6"]',
      "[data-proactive-time-input]",
      "[data-proactive-timezone-input]",
      '[data-proactive-channel-input="slack"]',
      "[data-proactive-discord-token-input]",
    ]) {
      expect(host.querySelector<HTMLButtonElement>(selector)?.disabled, selector).toBe(true);
    }
    expect(buttonByText(host, "Pause 4h")?.disabled).toBe(true);
    expect(buttonByText(host, "Run briefing now")?.disabled).toBe(true);
    act(() => {
      enableSwitch?.click();
    });
    await flush();
    expect(fake.settingsSnapshot().proactiveBot?.enabled).toBe(true);
    expect(host.querySelector("[data-proactive-status-header]")?.getAttribute("data-proactive-status-header")).toBe("active");
    expect(host.querySelector("[data-proactive-token-usage]")?.textContent).toBe("Daily tokens 0 of 50,000");

    // Switch proactivity level to briefings_only
    const briefingsOnlyBtn = host.querySelector<HTMLButtonElement>(
      '[data-proactive-level="briefings_only"]',
    );
    act(() => {
      briefingsOnlyBtn?.click();
    });
    await flush();
    expect(fake.settingsSnapshot().proactiveBot?.proactivityLevel).toBe("briefings_only");

    // Toggle Saturday weekday pill
    const satBtn = host.querySelector<HTMLButtonElement>('[data-proactive-weekday="6"]');
    act(() => {
      satBtn?.click();
    });
    await flush();
    expect(fake.settingsSnapshot().proactiveBot?.morningBriefingWeekdays).toContain(6);

    // Pause indefinitely then Resume
    act(() => {
      buttonByText(host, "Pause indefinitely")?.click();
    });
    await flush();
    expect(fake.settingsSnapshot().proactiveBot?.paused).toBe(true);
    expect(host.querySelector("[data-proactive-pause-status]")?.textContent).toContain(
      "Paused indefinitely.",
    );

    act(() => {
      buttonByText(host, "Resume")?.click();
    });
    await flush();
    expect(fake.settingsSnapshot().proactiveBot?.paused).toBe(false);
  });

  it("adds, mutes, unmutes, removes and puts back a channel, and marks the ones the bot added", async () => {
    const { fake, client, host } = mountSettingsCard();
    await flush();
    const saved = () => fake.settingsSnapshot().proactiveBot!;
    const click = async (label: string) => {
      const button = buttonByText(host, label);
      expect(button, label).not.toBeNull();
      act(() => button?.click());
      await flush();
    };
    const add = async (source: "slack" | "discord", value: string) => {
      const input = host.querySelector<HTMLInputElement>(`[data-proactive-channel-input="${source}"]`)!;
      act(() => setInputValue(input, value));
      act(() => input.closest("form")?.requestSubmit());
      await flush();
      expect(input.value).toBe("");
    };
    expect(host.querySelectorAll("[data-proactive-channels-empty]")).toHaveLength(2);

    // The first channels turn their source on. One already listed is not listed twice.
    await add("slack", "C08RELEASE, C09OPS");
    await add("slack", "C09OPS");
    await add("discord", "123456789012345678");
    expect(saved().sources.slackChannelIds).toEqual(["C08RELEASE", "C09OPS"]);
    expect(saved().sources).toMatchObject({ slackEnabled: true, discordEnabled: true, discordChannelIds: ["123456789012345678"] });

    // What the host knows about a channel gives it its name and says who added it.
    const details = { source: "slack" as const, id: "C08RELEASE", connectionId: "studio", name: "releases", addedBy: "bot" as const, addedAtMs: 1 };
    await act(async () => {
      await client.updateSettings({ proactiveBot: { ...saved(), sources: { ...saved().sources, channels: [details] } } });
    });
    await flush();
    const row = (id: string) => host.querySelector(`[data-proactive-channel="${id}"]`);
    expect(row("C08RELEASE")?.textContent).toContain("#releases");
    expect(row("C08RELEASE")?.textContent).toContain("Added by GOAT");
    expect(row("C09OPS")?.textContent).not.toContain("Added by GOAT");
    const before = saved();

    await click("Mute #releases");
    expect(saved().mutedChannels).toEqual(["slack:C08RELEASE"]);
    // It is unmuted on its own row, so the list of muted sources does not repeat it.
    expect(host.querySelector("[data-proactive-muted-chip]")).toBeNull();
    await click("Unmute #releases");
    expect(saved()).toEqual(before);

    await click("Mute #releases");
    const muted = saved();
    await click("Remove #releases");
    expect(saved().sources.slackChannelIds).toEqual(["C09OPS"]);
    expect(saved().mutedChannels).toEqual([]);
    expect(host.querySelector("[data-proactive-channel-undo]")?.textContent).toContain("#releases removed.");
    expect(document.activeElement).toBe(buttonByText(host, "Undo"));
    // Once: a later save on the card does not send the next Enter to Undo.
    const field = host.querySelector<HTMLInputElement>('[data-proactive-channel-input="slack"]')!;
    act(() => field.focus());
    await add("discord", "223456789012345678");
    expect(buttonByText(host, "Undo")).not.toBeNull();
    expect(document.activeElement).not.toBe(buttonByText(host, "Undo"));
    await click("Undo");
    expect(new Set(saved().sources.slackChannelIds)).toEqual(new Set(muted.sources.slackChannelIds));
    expect(saved().sources.channels).toContainEqual(details);
    expect(saved().mutedChannels).toEqual(muted.mutedChannels);
    expect(host.querySelector("[data-proactive-channel-undo]")).toBeNull();

    // Removed later from the chat: the old Undo does not come back with its old mute.
    await act(async () => {
      await client.updateSettings({ proactiveBot: { ...saved(), sources: { ...saved().sources, slackChannelIds: ["C09OPS"] } } });
    });
    await flush();
    expect(row("C08RELEASE")).toBeNull();
    expect(host.querySelector("[data-proactive-channel-undo]")).toBeNull();
  });

  it("keeps the typed channel ids and offers no undo when the change was not saved", async () => {
    const settings = { ...DEFAULT_PROACTIVE_BOT_SETTINGS, sources: { ...DEFAULT_PROACTIVE_BOT_SETTINGS.sources, slackChannelIds: ["C1"] } };
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
    };
    act(() => root.render(
      <ProactiveChannelList source="slack" settings={settings} disabled={false} inputStyle={{}} onChange={() => Promise.resolve(false)} />,
    ));
    const input = host.querySelector<HTMLInputElement>('[data-proactive-channel-input="slack"]')!;
    act(() => setInputValue(input, "C2"));
    act(() => input.closest("form")?.requestSubmit());
    act(() => buttonByText(host, "Remove C1")?.click());
    await flush();
    expect(input.value).toBe("C2");
    expect(host.querySelector("[data-proactive-channel-undo]")).toBeNull();
  });

  it("keeps a source that is off with channels listed off when one more is added", () => {
    const off = { ...DEFAULT_PROACTIVE_BOT_SETTINGS, sources: { ...DEFAULT_PROACTIVE_BOT_SETTINGS.sources, slackChannelIds: ["C1"] } };
    const next = addChannels("slack", ["C2"])(off);
    expect(next.sources).toMatchObject({ slackEnabled: false, slackChannelIds: ["C1", "C2"] });
  });

  it("handles write-only Discord token save and clear without exposing or logging raw token", async () => {
    const { fake, host } = mountSettingsCard();
    await flush();

    expect(host.querySelector("[data-proactive-discord-token-status]")?.textContent).toBe(
      "Not configured",
    );

    const tokenInput = host.querySelector<HTMLInputElement>("[data-proactive-discord-token-input]");
    expect(tokenInput?.type).toBe("password");
    act(() => {
      if (tokenInput) setInputValue(tokenInput, "secret-discord-token-xyz");
    });
    act(() => {
      buttonByText(host, "Save token")?.click();
    });
    await flush();

    expect(host.querySelector("[data-proactive-discord-token-status]")?.textContent).toBe(
      "Configured",
    );
    expect(tokenInput?.value).toBe("");
    expect(host.textContent).not.toContain("secret-discord-token-xyz");
    // Verify FakeHost redacted token in received frames
    const tokenFrames = fake.received.filter(
      (f) => f.type === "proactive_action" && f.action.action === "update_discord_token",
    );
    expect(tokenFrames.length).toBe(1);
    const first = tokenFrames[0];
    if (first && first.type === "proactive_action" && first.action.action === "update_discord_token") {
      expect(first.action.token).toBe("<redacted>");
    }

    act(() => {
      buttonByText(host, "Clear token")?.click();
    });
    await flush();
    expect(host.querySelector("[data-proactive-discord-token-status]")?.textContent).toBe(
      "Not configured",
    );
  });

  it("unmutes muted sources, runs briefing manually with honest result, and opens recent activity log", async () => {
    const { fake, client, host } = mountSettingsCard();
    await flush();

    await act(async () => {
      await client.command({
        type: "proactive_action",
        action: {
          action: "mute_source",
          kind: "github",
          sourceId: "goat-si/goat",
          muted: true,
        },
      });
    });
    await flush();

    expect(host.querySelector('[data-proactive-muted-chip="goat-si/goat"]')).not.toBeNull();
    const unmuteBtn = host.querySelector<HTMLButtonElement>('[data-proactive-unmute="goat-si/goat"]');
    act(() => {
      unmuteBtn?.click();
    });
    await flush();
    expect(fake.settingsSnapshot().proactiveBot?.mutedRepos).toEqual([]);
    expect(host.querySelector('[data-proactive-muted-chip="goat-si/goat"]')).toBeNull();

    // A manual run includes recent items, so it surfaces again while the first briefing is still unread.
    for (let run = 0; run < 2; run++) {
      act(() => {
        buttonByText(host, "Run briefing now")?.click();
      });
      await flush();
      expect(host.querySelector("[data-proactive-run-result]")?.textContent).toBe("Surfaced 4 updates.");
    }
    // A sweep that finds nothing new, for the log below.
    await act(async () => {
      await client.command({ type: "proactive_action", action: { action: "run_now" } });
    });

    // Open collapsible Recent activity log
    act(() => {
      buttonByText(host, "Recent activity log")?.click();
    });
    await flush();
    const log = host.querySelector<HTMLElement>("[data-proactive-audit-log]");
    expect(log).not.toBeNull();
    expect(log?.querySelector('[data-proactive-audit-row="nothing_to_do"]')).not.toBeNull();
    expect(log?.querySelector('[data-proactive-audit-row="surfaced"]')).not.toBeNull();
  });
});
