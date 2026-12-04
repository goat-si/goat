import { hashSource } from "generaltranslation/id";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";
import zh from "../../i18n/translations/zh.json";
import { VoiceEnvironmentSettings } from "./VoiceEnvironmentSettings";

const state = vi.hoisted(() => ({ locale: "en", choose: vi.fn() }));
vi.mock("../../i18n/I18nProvider", () => ({
  useGT: () => (source: string) =>
    state.locale === "zh"
      ? (zh as Record<string, string>)[hashSource({ source, dataFormat: "ICU" })]
      : source,
  useFormattingLocale: () => state.locale,
}));
vi.mock("@effect/atom-react", () => ({ useAtomValue: () => null }));
vi.mock("react-native", () => ({ View: "div", TextInput: "input" }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children: ReactNode }) => <p>{children}</p>,
}));
vi.mock("../../state/environments", () => ({ useEnvironments: () => ({ environments: [] }) }));
vi.mock("../../state/session", () => ({}));
vi.mock("../../state/server", () => ({}));
vi.mock("../../state/atom-registry", () => ({}));
vi.mock("../voice-input/voiceEnvironment", () => ({}));
vi.mock("../voice-input/mobileSpeechRequest", () => ({}));
vi.mock("../voice-input/voiceGrant", () => ({
  voiceGrantAtom: {},
  chooseVoiceEnvironment: state.choose,
}));
vi.mock("./components/SettingsSection", () => ({
  SettingsSection: ({ children }: { children: ReactNode }) => <div>{children}</div>,
}));
vi.mock("./components/SettingsActionRow", () => ({
  SettingsActionRow: ({ label, onPress }: { label: string; onPress: () => void }) => (
    <button onClick={onPress}>{label}</button>
  ),
}));

it("updates a visible save failure when the language changes without writing another preference", async () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  state.choose.mockImplementationOnce(() => {
    throw new Error("Storage unavailable");
  });
  try {
    await act(() => root.render(<VoiceEnvironmentSettings />));
    await act(() => container.querySelector("button")!.click());
    expect(container.textContent).toContain("Could not save the voice choice on this device.");
    state.locale = "zh";
    await act(() => root.render(<VoiceEnvironmentSettings />));
    expect(container.textContent).toContain(zh.f8bb612b628d0206);
    expect(state.choose).toHaveBeenCalledExactlyOnceWith(null);
  } finally {
    state.locale = "en";
    await act(() => root.unmount());
  }
});
