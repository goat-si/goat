// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ProviderDriverKind, ProviderInstanceId, type ServerProvider } from "@goat2/contracts";
import { GOAT2_ENVIRONMENT_ID } from "../../environment.ts";
import { loadWebLocale, setWebLocaleForTest, type WebTranslationKey } from "../../i18n/index.ts";
import ko from "../../i18n/translations/ko.ts";
import { installProviderPort, toServerProvider } from "../../providerPort.ts";
import { V1Boundary } from "../../V1Boundary.tsx";
import { WizardSteps } from "../ui/wizard";
import { AboutVersionTitle } from "./AboutVersionTitle";
import { AcpRegistrySearchStep } from "./AcpRegistrySearchStep";
import { AddProviderInstanceDialog } from "./AddProviderInstanceDialog";
import { AddProviderInstanceWizardSteps } from "./AddProviderInstanceWizardSteps";
import { CustomModelEditor } from "./CustomModelEditor";
import { descriptorFromPreset, descriptorPresetLabel, DESCRIPTOR_PRESETS_BY_KIND, validateDraft } from "./customModelEditor.logic";
import { MultipleAccountsNote } from "./MultipleAccountsNote";
import { ProviderAuthenticationSection } from "./ProviderAuthenticationSection";
import { ProviderInstallRow } from "./ProviderInstallRow";
import { ProviderEnvironmentSection, ProviderInstanceCard } from "./ProviderInstanceCard";
import { ProviderModelsSection } from "./ProviderModelsSection";
import { ProviderSettingsForm } from "./ProviderSettingsForm";
import { ProviderWizardAuthenticationStep } from "./ProviderWizardAuthenticationStep";
import { providerClients } from "./providerDriverMeta";
import { getProviderVersionAdvisoryPresentation } from "./providerStatus";
import { SecretInput } from "./SecretInput";
import { getProviderUpdateSidebarPillView } from "../ProviderUpdateLaunchNotification.logic";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const query = vi.hoisted(() => ({ data: null as unknown, error: null as string | null, isPending: false, refresh: () => {} }));
vi.mock("../../state/query", async (original) => ({ ...(await original<object>()), useEnvironmentQuery: () => query }));

const korean: Record<string, string> = ko;
const say = (key: WebTranslationKey, vars: Record<string, string | number> = {}) =>
  Object.entries(vars).reduce((text, [name, value]) => text.replaceAll("{" + name + "}", String(value)), korean[key] ?? key);
const codex = ProviderInstanceId.make("codex");
const codexDriver = ProviderDriverKind.make("codex");
const provider = (patch: Record<string, unknown> = {}): ServerProvider =>
  ({
    ...toServerProvider({
      instanceId: "codex",
      driver: "codex",
      enabled: true,
      probe: { installed: true, version: "1.0.0", status: "ready", checkedAt: "2026-12-06T00:00:00Z", auth: { status: "unauthenticated" }, models: [] },
    }),
    ...patch,
  }) as ServerProvider;

let host: HTMLDivElement;
let root: Root;
beforeEach(async () => {
  Object.assign(query, { data: null, error: null, isPending: false });
  window.matchMedia ??= (() => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} })) as never;
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  installProviderPort(null);
  setWebLocaleForTest(null);
});

/** Everything a person reads or hears: text, accessible names and placeholders. */
async function shown(node: ReactNode): Promise<string> {
  await act(async () => root.render(<V1Boundary>{node}</V1Boundary>));
  const attributes = [...document.body.querySelectorAll("[aria-label],[placeholder]")].flatMap((element) => [
    element.getAttribute("aria-label"),
    element.getAttribute("placeholder"),
  ]);
  return [document.body.textContent, ...attributes].join("\n");
}

const environment = { environmentId: GOAT2_ENVIRONMENT_ID, environmentLabel: "Studio", instanceId: codex };

it("shows the install row and its download progress in Korean, and follows a language change", async () => {
  query.data = { phase: "downloading", downloadedBytes: 1_500_000, totalBytes: 4_000_000, operationId: "op", message: null, installedVersion: null, version: "2" };
  const row = <ProviderInstallRow environmentId={GOAT2_ENVIRONMENT_ID} instanceId={codex} label="Codex" />;
  const text = await shown(row);
  expect(text).toContain(say("providerSetup.downloadedOf", { done: "1.5", total: "4.0" }));
  expect(text).toContain(say("providerSetup.downloadAria", { provider: "Codex" }));
  act(() => setWebLocaleForTest("en"));
  expect(host.textContent).toContain("Downloading 1.5 MB of 4.0 MB.");
  query.data = { phase: "idle", downloadedBytes: 0, totalBytes: null, operationId: null, message: null, installedVersion: "1", version: "2" };
  expect(await shown(<ProviderInstallRow key="idle" environmentId={GOAT2_ENVIRONMENT_ID} instanceId={codex} label="Codex" />)).toContain("Installed · v1. 2 is available.");
});

it("shows the setup step of the provider wizard in Korean", async () => {
  const step = (key: string, value: ServerProvider | undefined) => <ProviderWizardAuthenticationStep key={key} {...environment} provider={value} onFinish={() => {}} />;
  expect(await shown(step("checking", undefined))).toContain(say("providerSetup.checkingOn", { provider: "codex", environment: "Studio" }));
  const missing = await shown(step("install", provider({ installed: false, displayName: "Codex", message: undefined, setup: { canInstall: false } })));
  expect(missing).toContain(say("providerSetup.notInstalledOn", { provider: "Codex", environment: "Studio" }));
  expect(missing).toContain(say("welcome.providers.skip"));
});

it("shows the sign-in section in Korean, with the code inside the sentence", async () => {
  query.data = { instanceId: "codex", phase: "waiting", flowId: "f", authorizationUrl: null, expiresAt: null, message: null, interaction: { type: "deviceCode", id: "i", url: "https://example.com/device", userCode: "AB-12" } };
  const text = await shown(<ProviderAuthenticationSection {...environment} provider={provider()} readOnly={false} />);
  expect(text).toContain(say("providerSetup.enterCode", { code: "AB-12" }));
  expect(host.querySelector("code")?.textContent).toBe("AB-12");
  expect(text).toContain(say("providers.auth.finishInBrowser"));
});

it("shows the ACP registry search in Korean", async () => {
  query.data = { agents: [{ id: "demo", name: "Demo", version: "1", distribution: "binary", website: "https://example.com" }] };
  const text = await shown(
    <AcpRegistrySearchStep environmentId={GOAT2_ENVIRONMENT_ID} providerInstances={{}} onPrepared={() => {}} onManualConfiguration={() => {}} onLocalConfiguration={() => {}} />,
  );
  for (const key of ["providerSetup.chooseAgent", "providerSetup.searchAgents", "providerSetup.enterManually", "providerSetup.localAcpCommand"] as const) expect(text).toContain(say(key));
  expect(text).toContain(say("providerSetup.agentsFoundOne", { count: 1 }));
  expect(text).toContain(say("providerSetup.addAria", { name: "Demo" }));
});

it("shows the wizard steps, the dialog, the version button and the secret field in Korean", async () => {
  const steps = await shown(<AddProviderInstanceWizardSteps currentStep={1} summaries={["Codex", null, null, null]} instanceIdError={null} onNavigation={() => {}} />);
  expect(steps).toContain(say("providerSetup.wizardProgress"));
  expect(steps).toContain(say("providerSetup.wizardStepSummary", { step: say("providerSetup.provider"), number: 1, summary: "Codex" }));
  expect(steps).toContain(say("providerSetup.stepSetUp"));
  expect(steps).toContain(say("providerSetup.wizardStep", { step: say("providerSetup.stepIdentity"), number: 2 }));
  const english = await shown(<WizardSteps steps={["A", "B"]} currentStep={1} summaries={["x", null]} />);
  for (const name of ["Setup progress", "A, step 1, x", "B, step 2"]) expect(english.split("\n")).toContain(name);
  expect(await shown(<SecretInput configured value="" />)).toContain(say("providerSetup.secretStored"));
  expect(await shown(<AboutVersionTitle />)).toContain(say("providerSetup.copyVersion", { version: "" }).trim().split(" ")[0]);
  expect(await shown(<AddProviderInstanceDialog open environmentId={GOAT2_ENVIRONMENT_ID} environmentLabel="Studio" onOpenChange={() => {}} />)).toContain(
    say("providerSetup.addAccountOn", { environment: "Studio" }),
  );
});

it("shows the instance card, its variables and its models in Korean", async () => {
  const noop = () => {};
  const models = { hiddenModels: [], favoriteModels: [], modelOrder: [], onHiddenModelsChange: noop, onFavoriteModelsChange: noop, onToggleFavorite: noop, onModelOrderChange: noop };
  const card = await shown(
    <ProviderInstanceCard instanceId={codex} instance={{ driver: ProviderDriverKind.make("gone"), enabled: true }} driverOption={undefined} liveProvider={provider()} mode="editor" onUpdate={noop} onDelete={noop} {...models} />,
  );
  expect(card).toContain(say("providerSetup.driverUnavailable", { driver: "gone" }));
  expect(card).toContain(say("providerSetup.deleteInstance", { id: "codex" }));
  const variables = await shown(<ProviderEnvironmentSection environment={[{ name: "TOKEN", value: "x", sensitive: false }]} onChange={noop} />);
  expect(variables).toContain(say("providerSetup.envSensitive", { name: "TOKEN" }));
  const list = await shown(
    <ProviderModelsSection instanceId={codex} driverKind={codexDriver} models={[{ slug: "m1", name: "M1", isCustom: false, capabilities: null }] as never} customModels={[]} canManageCustomModels onChange={noop} {...models} hiddenModels={["m1"]} />,
  );
  expect(list).toContain(say("providerSetup.modelsHidden"));
});

it("shows the custom model editor in Korean and keeps the saved option label in English", async () => {
  const preset = DESCRIPTOR_PRESETS_BY_KIND[codexDriver]?.[0];
  if (!preset) throw new Error("codex has presets");
  const entry = { slug: "m", name: "m", capabilities: { optionDescriptors: [{ id: "x", label: "X", type: "boolean" }] } };
  const text = await shown(<CustomModelEditor instanceId="codex" driverKind={codexDriver} entry={entry as never} builtInModels={[]} onSave={() => {}} onCancel={() => {}} />);
  expect(text).toContain(say("providerSetup.optionNumber", { number: 1 }));
  expect(text).toContain(say("providerSetup.presetReasoning"));
  expect(descriptorPresetLabel(preset, (key) => key)).toBe("providerSetup.presetReasoning");
  expect(descriptorFromPreset(preset).label).toBe("Reasoning");
  expect(validateDraft({ slug: "m", name: "", descriptors: [{ ...descriptorFromPreset(preset), id: "" }] })).toBe(say("providerSetup.optionNeedsId", { number: 1 }));
});

it("shows the argument rows, the account note, the version advisory and the update notice in Korean", async () => {
  const definition = providerClients.get(ProviderDriverKind.make("acpRegistry"));
  if (!definition) throw new Error("acpRegistry is a known driver");
  const form = await shown(<ProviderSettingsForm definition={definition} value={{ source: "local", commandArgs: ["--acp"] }} idPrefix="t" variant="settings" onChange={() => {}} />);
  expect(form).toContain(say("providerSetup.executableHint"));
  expect(form).toContain(say("providerSetup.removeArgument", { number: 1 }));
  const signedIn = { instanceId: "codex", driver: "codex", enabled: true, probe: { installed: true, version: "1.0.0", status: "ready", checkedAt: "2026-12-06T00:00:00Z", auth: { status: "authenticated" }, models: [] } };
  installProviderPort({ subscribe: (listener) => (listener([signedIn as never]), () => {}), call: async () => ({}), watch: () => () => {} });
  expect(await shown(<MultipleAccountsNote environmentId={GOAT2_ENVIRONMENT_ID} driver={codexDriver} />)).toContain(say("providerSetup.multipleAccounts", { provider: "Codex" }));
  expect(getProviderVersionAdvisoryPresentation({ status: "behind_latest", latestVersion: "2.0.0" } as never)).toMatchObject({
    title: say("providerSetup.updateAvailable"),
    detail: say("providerSetup.updateInstall", { version: "v2.0.0" }),
  });
  const behind = provider({ updateState: { status: "unchanged", startedAt: null, finishedAt: "2026-12-06T00:00:00Z", message: null, output: null } });
  expect(getProviderUpdateSidebarPillView([behind])).toMatchObject({ title: say("providerSetup.stillBehindOne", { provider: "Codex" }), description: say("providerSetup.outdatedOne", { providers: "Codex" }) });
});
