// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  environments: [] as Array<{ environmentId: string; label: string }>,
}));

vi.mock("react-native", () => ({
  View: (props: { children?: ReactNode }) => <div>{props.children}</div>,
  TextInput: () => null,
}));
vi.mock("@effect/atom-react", () => ({ useAtomValue: () => null }));
vi.mock("@goat2/client-runtime/voice-input", () => ({}));
vi.mock("@goat2/client/speech-recommendation", () => ({ recommendSpeechModel: () => null }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <p>{props.children}</p>,
}));
vi.mock("../../state/environments", () => ({
  useEnvironments: () => ({ environments: mocks.environments }),
}));
vi.mock("../../state/session", () => ({
  readEnvironmentProxiedByHub: () => false,
  readEnvironmentScope: () => true,
  useEnvironmentScope: () => true,
  usePreparedConnection: () => ({ _tag: "None" }),
}));
vi.mock("../../state/server", () => ({ serverEnvironment: {} }));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: {} }));
vi.mock("../voice-input/voiceEnvironment", () => ({ voiceRequestContextsAtom: Symbol("contexts") }));
vi.mock("../voice-input/voiceGrant", () => ({
  chooseVoiceEnvironment: vi.fn(),
  voiceGrantAtom: Symbol("grant"),
}));
vi.mock("../voice-input/mobileSpeechRequest", () => ({ runMobileSpeechRequest: vi.fn() }));
vi.mock("./components/SettingsActionRow", () => ({
  SettingsActionRow: (props: { label: string; detail?: string }) => (
    <button type="button">
      {props.label}
      {props.detail ? ` · ${props.detail}` : ""}
    </button>
  ),
}));
vi.mock("./components/SettingsSection", () => ({
  SettingsSection: (props: { title?: string; children?: ReactNode }) => (
    <section aria-label={props.title}>{props.children}</section>
  ),
}));

import { VoiceEnvironmentSettings } from "./VoiceEnvironmentSettings";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

let unmount = () => {};
afterEach(() => unmount());

function render() {
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() => root.render(<VoiceEnvironmentSettings />));
  unmount = () => act(() => root.unmount());
  return container;
}

it("with no machine to choose, the page does not explain a machine choice", () => {
  mocks.environments = [];
  const container = render();
  expect([...container.querySelectorAll("button")].map((b) => b.textContent)).toEqual([
    "Use existing voice input · Selected",
  ]);
  expect(container.textContent).not.toMatch(/environment|machine/i);
});

it("with a paired machine listed, the note explains what choosing it does in machine words", () => {
  mocks.environments = [{ environmentId: "env", label: "Studio" }];
  const container = render();
  expect(container.textContent).toContain(
    "Choosing a machine sends this device's recordings there for transcription. This choice stays on this device.",
  );
  expect(container.textContent).not.toMatch(/environment/i);
});
