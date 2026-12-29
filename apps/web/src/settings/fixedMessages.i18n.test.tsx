// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { englishWebText, loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import ko from "../i18n/translations/ko.ts";
import { FIXED_MESSAGE_KEYS } from "./fixedMessageReader.ts";
import { localizeFixedMessage } from "./fixedMessages.ts";

beforeEach(async () => {
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
});
afterEach(() => {
  setWebLocaleForTest(null);
});

describe("fixed messages of modules that keep English", () => {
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
});
