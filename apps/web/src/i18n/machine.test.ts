// Coordinator copy decision 2026-12-07 (UX lane): strings about the machine say "Mac" on macOS, "PC" on Windows and
// "computer" on Linux, in every language, with the language's own grammar (Korean particles, French "cet", Russian
// cases, CJK spacing). These read the shipped catalogs through t(), the way the UI shows them.
import { afterEach, describe, expect, it } from "vitest";
import en from "./translations/en.json";
import { loadWebLocale, t, type WebLocale, type WebTranslationKey } from "./index.ts";
import { MACHINE_PLACEHOLDER, machineKind, namesMachine } from "./machine.ts";

const g = globalThis as { window?: { goat2Desktop?: { platform: string } } | undefined };
const original = g.window;
function onPlatform(platform: string) {
  g.window = { ...(original ?? {}), goat2Desktop: { platform } };
}
afterEach(() => {
  g.window = original;
});

const LOCALES: readonly WebLocale[] = ["en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"];
const machineKeys = (Object.keys(en) as WebTranslationKey[]).filter((key) => namesMachine(en[key]));

describe("the machine a string names follows its platform", () => {
  it("classifies the desktop bridge's and the browser's platform names", () => {
    expect(["darwin", "MacIntel", "", "iPhone"].map(machineKind)).toEqual(["mac", "mac", "mac", "mac"]);
    expect(["win32", "Win32", "Windows"].map(machineKind)).toEqual(["windows", "windows", "windows"]);
    expect(["linux", "Linux x86_64", "X11"].map(machineKind)).toEqual(["linux", "linux", "linux"]);
  });

  it.each([
    ["darwin", "en", "providers.state.notFound", "Not found on this Mac"],
    ["win32", "en", "providers.state.notFound", "Not found on this PC"],
    ["linux", "en", "onboarding.j1.title", "Make this computer your Home"],
    ["win32", "ko", "onboarding.j1.title", "이 PC를 홈으로 설정하기"],
    ["linux", "ko", "providers.cloud.claudeCloud.optIn", "봇이 긴 작업을 Claude 클라우드 머신에 넘겨서 이 컴퓨터가 잠자기 상태여도 계속 실행돼요. 같은 Claude 계정을 사용해요."],
    ["darwin", "ko", "onboarding.j1.title", "이 Mac을 홈으로 설정하기"],
    ["linux", "fr", "providers.state.notFound", "Introuvable sur cet ordinateur"],
    ["win32", "fr", "onboarding.j3.failed", "Ce PC n’a pas pu rejoindre : {message}"],
    ["linux", "ru", "providers.state.notFound", "Не найден на этом компьютере"],
    ["linux", "ru", "onboarding.j1.title", "Сделайте этот компьютер своим Home"],
    ["win32", "ja", "onboarding.j1.title", "この PC をホームにする"],
    ["linux", "ja", "onboarding.j1.title", "このコンピューターをホームにする"],
    ["linux", "zh", "providers.detail.thisMac", "这台电脑"],
    ["win32", "zh", "desktop.quitUnknown", "此 PC 上运行的工作可能会停止"],
    ["linux", "de", "providers.catalog.groupMac", "Auf diesem Computer"],
    ["linux", "de", "desktop.updateInstallNeedsAdmin", "Ihr Konto kann nicht in GOAT oder dessen Ordner schreiben; für Updates ist daher ein Administrator erforderlich. Server, mit denen diese App verbunden ist, einschließlich der SSH-Laufzeit dieses Computers, aktualisieren sich weiterhin selbst."],
    ["linux", "ru", "desktop.updateInstallNeedsAdmin", "У вашей учётной записи нет прав на запись в GOAT или его папку, поэтому для установки обновлений нужен администратор. Серверы, к которым подключается приложение, включая среду SSH этого компьютера, продолжают обновляться самостоятельно."],
  ] as const)("%s %s %s", async (platform, locale, key, expected) => {
    await loadWebLocale(locale);
    onPlatform(platform);
    expect(t(key, undefined, locale)).toBe(expected);
  });

  it("leaves a caller's machine name alone", async () => {
    await loadWebLocale("en");
    onPlatform("win32");
    expect(t("inbox.onMachine", { machine: "Studio" }, "en")).toBe("On Studio");
    expect(t("onboarding.j4.title", { machineName: "Studio" }, "en")).toBe("Studio wants to join your Home");
  });

  it("no machine string keeps Mac or an unfilled placeholder off macOS, in any language", async () => {
    expect(machineKeys.length).toBeGreaterThanOrEqual(30);
    const wrong: string[] = [];
    for (const locale of LOCALES) {
      await loadWebLocale(locale);
      for (const platform of ["win32", "linux"]) {
        onPlatform(platform);
        for (const key of machineKeys) {
          const shown = t(key, { name: "Codex", peerName: "Studio", message: "x", count: 2, error: "x" }, locale);
          if (/\bMac\b/.test(shown) || MACHINE_PLACEHOLDER.test(shown)) wrong.push(`${platform} ${locale} ${key}: ${shown}`);
        }
      }
    }
    expect(wrong).toEqual([]);
  });
});
