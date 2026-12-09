import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("expo-notifications", () => ({
  AndroidImportance: { DEFAULT: 3, HIGH: 4 },
  AndroidNotificationVisibility: { PRIVATE: 0, PUBLIC: 1 },
}));

import { SUPPORTED_LOCALES } from "../../i18n/locales";
import {
  BOT_REPLIES_CHANNEL_ID,
  NEEDS_YOU_CHANNEL_ID,
  PUSH_CHANNEL_GROUP_ID,
  TURN_UPDATES_CHANNEL_ID,
  ensureGoatPushChannels,
  goatPushChannels,
  pushChannelCopy,
} from "./pushChannels";

describe("goatPushChannels", () => {
  it("keeps bot replies and turn updates quiet and makes needs_you a distinct high-importance alert", () => {
    const [botReplies, needsYou, turnUpdates] = goatPushChannels("en");
    expect(botReplies?.id).toBe("bot_replies");
    expect(botReplies?.input).toMatchObject({ importance: 3, groupId: PUSH_CHANNEL_GROUP_ID, enableVibrate: true });
    expect(needsYou?.id).toBe("needs_you");
    expect(needsYou?.input).toMatchObject({ importance: 4, groupId: PUSH_CHANNEL_GROUP_ID, enableVibrate: true });
    expect(turnUpdates?.id).toBe("turn_updates");
    expect(turnUpdates?.input).toMatchObject({ importance: 3, groupId: PUSH_CHANNEL_GROUP_ID, enableVibrate: true });
    expect(needsYou?.input.vibrationPattern).not.toEqual(botReplies?.input.vibrationPattern);
    // A short single pulse for replies; a longer repeated pattern for needs_you.
    const total = (pattern: ReadonlyArray<number> | null | undefined) => (pattern ?? []).reduce((a, b) => a + b, 0);
    expect(total(needsYou?.input.vibrationPattern)).toBeGreaterThan(total(botReplies?.input.vibrationPattern));
  });

  it("has a name and description for both channels in every supported locale", () => {
    const names = new Set<string>();
    for (const locale of SUPPORTED_LOCALES) {
      const copy = pushChannelCopy(locale);
      for (const text of [
        copy.group,
        copy.botReplies,
        copy.botRepliesDescription,
        copy.needsYou,
        copy.needsYouDescription,
        copy.turnUpdates,
        copy.turnUpdatesDescription,
      ]) {
        expect(text.trim().length).toBeGreaterThan(0);
      }
      names.add(copy.needsYou);
    }
    expect(SUPPORTED_LOCALES.length).toBe(9);
    expect(names.size).toBeGreaterThan(1);
  });

  it("matches regional tags to their language and falls back to English", () => {
    expect(pushChannelCopy("de-AT")).toEqual(pushChannelCopy("de"));
    expect(pushChannelCopy("pt_BR")).toEqual(pushChannelCopy("pt-BR"));
    expect(pushChannelCopy("pt-PT")).toEqual(pushChannelCopy("pt-BR"));
    expect(pushChannelCopy("zh-Hans-CN")).toEqual(pushChannelCopy("zh"));
    expect(pushChannelCopy("xx")).toEqual(pushChannelCopy("en"));
  });
});

describe("ensureGoatPushChannels", () => {
  it("creates the group and both channels on Android without touching legacy channels", async () => {
    const api = {
      setNotificationChannelGroupAsync: vi.fn(async () => null),
      setNotificationChannelAsync: vi.fn(async (_id: string, _input: unknown) => null),
    };
    await expect(ensureGoatPushChannels("android", "ko", api)).resolves.toBe(true);
    expect(api.setNotificationChannelGroupAsync).toHaveBeenCalledWith(PUSH_CHANNEL_GROUP_ID, {
      name: pushChannelCopy("ko").group,
    });
    expect(api.setNotificationChannelAsync.mock.calls.map((call) => call[0])).toEqual([
      BOT_REPLIES_CHANNEL_ID,
      NEEDS_YOU_CHANNEL_ID,
      TURN_UPDATES_CHANNEL_ID,
    ]);
    expect(api).not.toHaveProperty("deleteNotificationChannelAsync");
  });

  it("does nothing off Android", async () => {
    const api = { setNotificationChannelGroupAsync: vi.fn(), setNotificationChannelAsync: vi.fn() };
    await expect(ensureGoatPushChannels("ios", "en", api)).resolves.toBe(false);
    expect(api.setNotificationChannelAsync).not.toHaveBeenCalled();
  });

  it("reports a failure instead of throwing, so startup continues", async () => {
    const api = {
      setNotificationChannelGroupAsync: vi.fn(async () => null),
      setNotificationChannelAsync: vi.fn(async () => {
        throw new Error("channel");
      }),
    };
    await expect(ensureGoatPushChannels("android", "en", api)).resolves.toBe(false);
  });
});
