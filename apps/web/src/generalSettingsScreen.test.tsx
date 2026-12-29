// @vitest-environment jsdom
// GeneralSettingsScreen component integration: sections, Korean copy, live host toggles, loading states, and the
// text generation model picker (helpers and snooze persistence are in generalSettings.test.tsx).
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeAll, describe, expect, it, vi } from "vitest";
import { ModelPicker as DeferredModelPicker } from "./providers/deferredModelPicker.ts";
import { RegistryContext } from "@effect/atom-react";
import { DEFAULT_SNOOZE_PRESETS } from "@goat2/contracts";
import { HostClient } from "./host/client.ts";
import { demoWorld } from "./host/demoWorld.ts";
import { FakeHost } from "./host/fakeHost.ts";
import { HostProvider } from "./host/HostProvider.tsx";
import { setWebLocaleForTest } from "./i18n/index.ts";
import ko from "./i18n/translations/ko.ts";
import { demoProviderEntries } from "./host/fakeProviders.ts";
import { memoryStorage } from "./host/outbox.ts";
import { ProvidersProvider } from "./providers/context.tsx";
import { favoriteKey } from "./providers/favorites.ts";
import type { HostProviderPort } from "./providers/hostProviderPort.ts";
import { ModelChip } from "./providers/ModelChip.tsx";
import type { ClientFrame, CommandResult } from "./host/wire.ts";
import { toastManager } from "./components/ui/toast";
import { appAtomRegistry } from "./rpc/atomRegistry";
import { getClientSettings } from "./hooks/useSettings";
import { DEFAULT_HOST_SETTINGS, THREAD_TITLE_INSTRUCTIONS_MAX_UTF16 } from "./generalSettingsHost";
import { __liveSnoozeHostForTests, getSnoozeSettings, updateSnoozeSettings } from "./generalSnoozePrefs";
import { GeneralSettingsScreen } from "./GeneralSettingsScreen";
import { V1I18n } from "./i18n";
import {
  installGeneralSettingsTestHooks,
  setMountedCleanup,
  unmountMounted,
  flushMacrotasks,
  createConnectedHost,
  ManualTransport,
  mountScreen,
} from "./__tests__/generalSettingsKit.ts";

installGeneralSettingsTestHooks();
beforeAll(() => DeferredModelPicker.preload());

const getSwitch = (container: HTMLElement, ariaLabel: string) =>
  container.querySelector<HTMLElement>(`[role="switch"][aria-label="${ariaLabel}"]`);

async function setFieldValue(el: HTMLInputElement | HTMLTextAreaElement, value: string, focus = false) {
  const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  const setter = Object.getOwnPropertyDescriptor(proto, "value")!.set!;
  await act(async () => {
    if (focus) el.focus();
    setter.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function clickAndFlush(el: HTMLElement) {
  await act(async () => el.click());
  await flushMacrotasks();
}

function mountCustomTree(client: HostClient, content: ReactNode, providerPort?: HostProviderPort) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const inner = createElement(
    V1I18n,
    null,
    createElement(RegistryContext.Provider, { value: appAtomRegistry }, content),
  );
  const withProviders = providerPort
    ? createElement(ProvidersProvider, { port: providerPort } as unknown as React.ComponentProps<typeof ProvidersProvider>, inner)
    : inner;
  act(() => {
    root.render(
      createElement(
        HostProvider,
        { value: { client, now: () => new Date("2026-11-30T09:00:00.000Z"), desktop: true, build: null } } as Parameters<typeof HostProvider>[0],
        withProviders,
      ),
    );
  });
  setMountedCleanup(() => {
    act(() => root.unmount());
    container.remove();
  });
  return container;
}

describe("GeneralSettingsScreen component integration", () => {
  it("renders Korean snooze previews in General settings", async () => {
    setWebLocaleForTest("ko");
    updateSnoozeSettings({ snoozePresets: [{ kind: "at", day: "tomorrow", time: "09:00" }] });
    const container = mountScreen(null);
    const label = ko["settings.general.snooze.optionGroupAria"].replace("{index}", "1");
    expect(container.querySelector(`[role="group"][aria-label="${label}"] .ml-auto .text-foreground`)?.textContent).toBe(
      ko["common.generalSnoozeWhenTomorrow"],
    );
  });

  it("shows why keep awake is unavailable and enables it when supported", async () => {
    const fake = new FakeHost(demoWorld(), { connect: "open", now: () => "2026-11-30T09:00:00.000Z" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "general-settings" });
    const container = mountScreen(client);
    expect(container.textContent).not.toContain("This machine can't keep itself awake.");
    await flushMacrotasks();
    expect(container.querySelector('[aria-label="Keep awake while agents work"]')?.getAttribute("aria-disabled")).toBe("true");
    expect(container.textContent).toContain("This machine can't keep itself awake.");
    await act(async () => client.close());
    expect(container.textContent).not.toContain("This machine can't keep itself awake.");
  });

  it("enables keep awake when supported", async () => {
    const { fake, client } = await createConnectedHost();
    const container = mountScreen(client);
    await flushMacrotasks();
    await act(async () => fake.setKeepAwakeSupported(true));

    const toggle = getSwitch(container, "Keep awake while agents work")!;
    expect(toggle.getAttribute("aria-disabled")).not.toBe("true");
    expect(toggle.getAttribute("aria-checked")).toBe("true");
    await clickAndFlush(toggle);
    expect(fake.received).toContainEqual(expect.objectContaining({ type: "update_settings", keepAwakeWhileAgentsWork: false }));
    expect(toggle.getAttribute("aria-checked")).toBe("false");

    // Display keep-awake switch disables automatically when keep-awake is turned off.
    const displayToggle = getSwitch(container, "Keep display awake while active")!;
    expect(displayToggle.getAttribute("aria-disabled")).toBe("true");

    await clickAndFlush(toggle);
    expect(displayToggle.getAttribute("aria-disabled")).not.toBe("true");
    expect(displayToggle.getAttribute("aria-checked")).toBe("false");
    await clickAndFlush(displayToggle);
    expect(fake.received).toContainEqual(expect.objectContaining({ type: "update_settings", keepAwakeDisplay: true }));
    expect(displayToggle.getAttribute("aria-checked")).toBe("true");
    client.close();
  });

  it("renders all sections and honest local-only disclosures for unwired client preferences", async () => {
    const { client } = await createConnectedHost();
    const container = mountScreen(client);
    await flushMacrotasks();

    expect([...container.querySelectorAll("h2")].map((el) => el.textContent?.trim())).toEqual([
      "General", "New work", "Composer", "Snooze", "Usage limits", "Text generation", "Confirmations",
    ]);
    expect(container.textContent).toContain("Tool calls in chat");
    expect(container.textContent).toContain("Saved locally on this device. Quit shortcut behavior applies in the desktop app.");
    for (const removed of [
      "awaiting composer runtime wiring",
      "Collapse composer on scroll",
      "Saved locally on this device. Applied live",
      "not yet wired to the host runtime",
      "awaiting sidebar and desktop shell wiring",
      "awaiting desktop shell wiring",
    ]) {
      expect(container.textContent).not.toContain(removed);
    }
    expect(container.querySelector('[aria-label="Collapse composer on scroll"]')).toBeNull();
    expect(typeof getClientSettings().composerCollapseOnScroll).toBe("boolean");
    client.close();
  }, 15_000);

  it("localizes GeneralSettingsScreen headings, controls, and notices in Korean", async () => {
    setWebLocaleForTest("ko");
    const { client } = await createConnectedHost();
    const container = mountScreen(client);
    await flushMacrotasks();

    expect([...container.querySelectorAll("h2")].map((el) => el.textContent?.trim())).toEqual([
      "일반", "새 작업", "입력창", "다시 알림", "사용량 한도", "텍스트 생성", "확인 창",
    ]);
    for (const text of [
      "시간 표시 형식",
      "이 기기에서 실행 중인 작업이 있으면 유휴 절전 모드로 들어가지 않아요. 노트북 덮개를 닫으면 절전 모드로 들어갈 수 있어요.",
      "슬래시 메뉴에 스킬 표시",
      "항목 추가",
      "이 기기에 저장돼요. 종료 단축키 동작은 데스크톱 앱에서 적용돼요.",
      "커밋과 Pull Request 작성",
      "Pull Request 템플릿 따르기",
    ]) {
      expect(container.textContent).toContain(text);
    }
    expect(container.querySelector('textarea[aria-label="스레드 제목 지침"]')).not.toBeNull();
    client.close();
  }, 15_000);

  it("keeps title and commit instructions in work while the page is away, and never saves them over newer ones", async () => {
    const { fake, client } = await createConnectedHost();
    await act(async () => {
      await client.command({ type: "update_settings", sourceControlWritingStyle: "custom" } as Parameters<HostClient["command"]>[0]);
    });
    const open = async () => { unmountMounted(); const c = mountScreen(client); await flushMacrotasks(); return c; };
    let container = await open();
    const field = (label: string) => container.querySelector<HTMLTextAreaElement>(`textarea[aria-label="${label}"]`)!;
    const otherLabel = [...container.querySelectorAll("textarea")]
      .map((el) => el.getAttribute("aria-label")!)
      .find((label) => label !== "Thread title instructions")!;
    const labels = ["Thread title instructions", otherLabel];

    for (const label of labels) await setFieldValue(field(label), "Half a rule");
    container = await open();
    for (const label of labels) expect(field(label).value).toBe("Half a rule");

    await act(async () => {
      await client.command({ type: "update_settings", threadTitleInstructions: "Theirs" } as Parameters<HostClient["command"]>[0]);
    });
    await flushMacrotasks();
    const saves = () => fake.received.filter((f) => f.type === "update_settings" && f.threadTitleInstructions !== undefined).length;
    const before = saves();
    await act(async () => { field(labels[0]!).focus(); field(labels[0]!).blur(); });
    await flushMacrotasks();
    expect(saves()).toBe(before);
    expect(field(labels[0]!).value).toBe("Half a rule");

    await act(async () =>
      [...container.querySelectorAll<HTMLButtonElement>("[data-kept-text-changed] button")]
        .find((b) => b.textContent === "Use the new version")!
        .click(),
    );
    expect(field(labels[0]!).value).toBe("Theirs");
    client.close();
  });

  it("wires live HostSettings toggles and threadTitleInstructions blur/reset to update_settings", async () => {
    const { fake, client } = await createConnectedHost();
    const container = mountScreen(client);
    await flushMacrotasks();

    // 1. newWorktreesStartFromOrigin moved to Projects & Git
    expect(getSwitch(container, "Start new worktrees from remote by default")).toBeNull();

    // 2. Edit threadTitleInstructions and blur -> sends trimmed value via update_settings
    const textarea = container.querySelector<HTMLTextAreaElement>('textarea[aria-label="Thread title instructions"]')!;
    expect(textarea).not.toBeNull();
    const titleUpdateFrames = () =>
      fake.received.filter(
        (f): f is Extract<typeof f, { type: "update_settings" }> =>
          f.type === "update_settings" && f.threadTitleInstructions !== undefined,
      );

    await setFieldValue(textarea, "  Prefix with area name.  ", true);
    await act(async () => textarea.blur());
    await flushMacrotasks();
    expect(titleUpdateFrames().at(-1)?.threadTitleInstructions).toBe("Prefix with area name.");

    // 3. Over-limit instructions show inline alert and do not dispatch update_settings
    const countBeforeOverflow = titleUpdateFrames().length;
    await setFieldValue(textarea, "z".repeat(THREAD_TITLE_INSTRUCTIONS_MAX_UTF16 + 5), true);
    await act(async () => textarea.blur());
    await flushMacrotasks();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("4096");
    expect(titleUpdateFrames()).toHaveLength(countBeforeOverflow);

    // 4. Text generation model & host switches
    expect(
      container.querySelector<HTMLElement>(
        `button[aria-label="Text generation model: ${DEFAULT_HOST_SETTINGS.textGenerationModelSelection.model}"]`,
      ),
    ).not.toBeNull();

    const templates = getSwitch(container, "Follow pull request templates")!;
    expect(templates).not.toBeNull();
    await clickAndFlush(templates);
    expect(fake.received).toContainEqual(expect.objectContaining({ type: "update_settings", followChangeRequestTemplates: false }));

    const finalConfirm = getSwitch(container, "Final confirmation before external actions")!;
    expect(finalConfirm?.getAttribute("aria-checked")).toBe("false");
    await clickAndFlush(finalConfirm);
    expect(fake.received).toContainEqual(expect.objectContaining({ type: "update_settings", finalConfirm: true }));
    client.close();
  }, 15_000);

  it("P1-1: disables host controls while loading, on disconnected HostClient, and when null client", async () => {
    const assertDisabled = (c: HTMLElement, disabled: boolean) => {
      expect(getSwitch(c, "Follow pull request templates")?.getAttribute("aria-disabled")).toBe(disabled ? "true" : null);
      expect(c.querySelector<HTMLTextAreaElement>('textarea[aria-label="Thread title instructions"]')?.disabled).toBe(disabled);
    };

    // 1. Null client -> unavailable
    const c1 = mountScreen(null);
    assertDisabled(c1, true);
    expect(c1.textContent).toContain("Host settings are not available on this connection.");
    unmountMounted();

    // 2. Non-null HostClient loading (waiting for first settings frame)
    const tLoading = new ManualTransport("open");
    const loadingClient = new HostClient(tLoading, { outbox: memoryStorage(), cache: null, demo: null });
    const c2 = mountScreen(loadingClient);
    assertDisabled(c2, true);
    expect(c2.textContent).toContain("Loading host settings…");
    expect(c2.textContent).not.toContain("Host settings are not available on this connection.");

    // First settings frame arrives -> controls become enabled
    act(() => tLoading.emit({ type: "settings", subId: tLoading.lastSettingsSubId()!, settings: DEFAULT_HOST_SETTINGS }));
    expect(c2.querySelector<HTMLTextAreaElement>('textarea[aria-label="Thread title instructions"]')?.disabled).toBe(false);

    // 3. Disconnected non-null HostClient -> disabled with unavailable message
    act(() => tLoading.setState("closed"));
    await flushMacrotasks(30);
    expect(c2.querySelector<HTMLTextAreaElement>('textarea[aria-label="Thread title instructions"]')?.disabled).toBe(true);
    expect(c2.textContent).toContain("Host settings are not available on this connection.");
    loadingClient.close();
  }, 15_000);

  it("P1-1: ThreadTitleInstructionsRow Reset suppresses blur-save race and preserves draft when reset fails", async () => {
    const transport = new ManualTransport("open");
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const container = mountScreen(client);
    act(() =>
      transport.emit({
        type: "settings",
        subId: transport.lastSettingsSubId()!,
        settings: { ...DEFAULT_HOST_SETTINGS, threadTitleInstructions: "Existing rule" },
      }),
    );

    const textarea = container.querySelector<HTMLTextAreaElement>('textarea[aria-label="Thread title instructions"]')!;
    await setFieldValue(textarea, "Unsaved draft edit", true);

    const resetBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Reset thread title instructions to default"]')!;
    expect(resetBtn).not.toBeNull();

    // Mousedown on Reset must be prevented so textarea does not blur-save before click.
    const mouseDown = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
    act(() => resetBtn.dispatchEvent(mouseDown));
    expect(mouseDown.defaultPrevented).toBe(true);

    const replyLastReset = async (result: Partial<CommandResult>) => {
      act(() => resetBtn.click());
      const req = transport.sent.findLast(
        (f): f is Extract<ClientFrame, { type: "update_settings" }> => f.type === "update_settings",
      )!;
      expect(req.threadTitleInstructions).toBe("");
      await act(async () => {
        transport.emit({ type: "command_result", reqId: req.reqId, ...result } as CommandResult);
        await Promise.resolve();
        await Promise.resolve();
      });
    };

    // Failed reset keeps draft intact and shows alert.
    await replyLastReset({ ok: false, error: { code: "internal", reason: "internal", message: "disk full", retryable: true } });
    expect(textarea.value).toBe("Unsaved draft edit");
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("disk full");

    // Successful reset clears textarea.
    await replyLastReset({ ok: true, value: {} });
    expect(textarea.value).toBe("");
    client.close();
  }, 15_000);

  it("persists Composer, Confirmations, and Snooze settings changes, and toasts when the host refuses a save", async () => {
    const { client } = await createConnectedHost();
    const container = mountScreen(client);
    await flushMacrotasks();

    const richTextSwitch = getSwitch(container, "Rich text composer")!;
    expect(richTextSwitch.getAttribute("aria-checked")).toBe("true");
    await act(async () => { richTextSwitch.click(); await Promise.resolve(); });
    expect(getClientSettings().composerRichTextEnabled).toBe(false);

    const unpinSwitch = getSwitch(container, "Confirm thread unpinning")!;
    expect(unpinSwitch.getAttribute("aria-checked")).toBe("false");
    await act(async () => { unpinSwitch.click(); await Promise.resolve(); });
    expect(getClientSettings().confirmThreadUnpin).toBe(true);

    const addOptionBtn = [...container.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes("Add option"))!;
    expect(addOptionBtn).not.toBeNull();
    expect(getSnoozeSettings().snoozePresets).toHaveLength(DEFAULT_SNOOZE_PRESETS.length);
    await act(async () => { addOptionBtn.click(); await Promise.resolve(); });
    expect(getSnoozeSettings().snoozePresets).toHaveLength(DEFAULT_SNOOZE_PRESETS.length + 1);

    const resetSnoozeBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Reset snooze options to default"]')!;
    expect(resetSnoozeBtn).not.toBeNull();
    await act(async () => { resetSnoozeBtn.click(); await Promise.resolve(); });
    expect(getSnoozeSettings().snoozePresets).toEqual(DEFAULT_SNOOZE_PRESETS);

    // Host refusal shows error toast and restores host's value.
    const toastSpy = vi.spyOn(toastManager, "add");
    __liveSnoozeHostForTests(async () => ({ ok: false, error: { code: "invalid_request", message: "denied" } }) as never);

    const autoResumeSwitch = getSwitch(container, "Resume after usage limits")!;
    const snoozeLimitedSwitch = getSwitch(container, "Snooze until limits reset")!;
    await act(async () => {
      autoResumeSwitch.click();
      await Promise.resolve();
      await Promise.resolve();
      snoozeLimitedSwitch.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(getSnoozeSettings()).toMatchObject({ autoResumeLimitedThreads: false, snoozeLimitedThreads: false });
    expect(toastSpy).toHaveBeenCalledWith(expect.objectContaining({ type: "error", title: "Setting not saved" }));
    expect(toastSpy).toHaveBeenCalledTimes(2);

    __liveSnoozeHostForTests();
    await act(async () => snoozeLimitedSwitch.click());
    expect(getSnoozeSettings().snoozeLimitedThreads).toBe(true);
    client.close();
  }, 15_000);

  it("P1-4: SnoozePresetsRow NumberField edit + blur out of list sorts using the new committed value without reverting", async () => {
    updateSnoozeSettings({ snoozePresets: [{ kind: "after", minutes: 60 }, { kind: "after", minutes: 180 }] });
    const { client } = await createConnectedHost();
    const container = mountScreen(client);
    await flushMacrotasks();

    const outsideButton = document.createElement("button");
    outsideButton.textContent = "Outside";
    document.body.appendChild(outsideButton);

    const amountInputs = container.querySelectorAll<HTMLInputElement>('input[aria-label="Amount"]');
    expect(amountInputs).toHaveLength(2);
    const firstAmount = amountInputs[0]!;
    expect(firstAmount.value).toBe("1");

    await setFieldValue(firstAmount, "5", true);
    await act(async () => {
      outsideButton.focus();
      firstAmount.dispatchEvent(new FocusEvent("blur", { bubbles: true, relatedTarget: outsideButton }));
      await Promise.resolve();
    });
    await flushMacrotasks();

    expect(getSnoozeSettings().snoozePresets).toEqual([{ kind: "after", minutes: 180 }, { kind: "after", minutes: 300 }]);
    outsideButton.remove();
    client.close();
  }, 15_000);

  it("P1-2: Text generation model picker uses unified ModelChip and shares goat2.favoriteModels with composer ModelChip", async () => {
    const entries = demoProviderEntries("2026-11-30T09:00:00.000Z");
    const codex = entries.find((e) => e.instanceId === "codex")!;
    const pickedModel = codex.probe.models.find((m) => m.slug !== DEFAULT_HOST_SETTINGS.textGenerationModelSelection.model)!;
    const providerPort: HostProviderPort = {
      subscribe: (listener) => { listener(entries); return () => {}; },
      onRefused: () => () => {},
      watchState: () => () => {},
      call: async () => undefined,
      watch: () => () => {},
      dispose: () => {},
    };

    const { fake, client } = await createConnectedHost();
    const container = mountCustomTree(
      client,
      createElement(
        "div",
        null,
        createElement("div", { "data-testid": "settings-host" }, createElement(GeneralSettingsScreen)),
        createElement(
          "div",
          { "data-testid": "composer-host" },
          createElement(ModelChip, {
            selection: { instanceId: codex.instanceId, model: codex.probe.models[0]!.slug },
            label: "Composer",
            onChange: () => {},
          }),
        ),
      ),
      providerPort,
    );
    await flushMacrotasks();

    const settingsHost = container.querySelector<HTMLElement>('[data-testid="settings-host"]')!;
    const composerHost = container.querySelector<HTMLElement>('[data-testid="composer-host"]')!;

    // 1. Open Settings > General text generation model picker (unified ModelChip)
    const settingsTrigger = settingsHost.querySelector<HTMLButtonElement>(
      `button[aria-label="Text generation model: ${DEFAULT_HOST_SETTINGS.textGenerationModelSelection.model}"]`,
    )!;
    expect(settingsTrigger?.disabled).toBe(false);
    await act(async () => settingsTrigger.click());

    const settingsPanel = document.querySelector<HTMLElement>("[data-model-panel]")!;
    expect(settingsPanel).not.toBeNull();

    // 2. Star a model inside Settings > General and verify goat2.favoriteModels is updated
    const starBtn = settingsPanel.querySelector<HTMLButtonElement>(`button[aria-label="Add ${pickedModel.name} to favorites"]`)!;
    expect(starBtn).not.toBeNull();
    await act(async () => starBtn.click());
    expect(JSON.parse(localStorage.getItem("goat2.favoriteModels") ?? "[]")).toContain(
      favoriteKey(codex.instanceId, pickedModel.slug),
    );

    // 3. Pick that model -> sends update_settings with textGenerationModelSelection
    const modelRowBtn = [...settingsPanel.querySelectorAll<HTMLButtonElement>("button[data-model-row]")].find(
      (btn) => btn.textContent?.trim() === pickedModel.name,
    )!;
    expect(modelRowBtn).not.toBeNull();
    await clickAndFlush(modelRowBtn);
    const modelFrames = fake.received.filter(
      (f): f is Extract<typeof f, { type: "update_settings" }> =>
        f.type === "update_settings" && f.textGenerationModelSelection !== undefined,
    );
    expect(modelFrames.at(-1)?.textGenerationModelSelection).toMatchObject({
      instanceId: codex.instanceId,
      model: pickedModel.slug,
    });

    // 4. Open composer ModelChip and verify starred model is synced in both provider tab and Favorites tab
    const composerTrigger = composerHost.querySelector<HTMLButtonElement>(
      `button[aria-label="Composer model: ${codex.probe.models[0]!.slug}"]`,
    )!;
    expect(composerTrigger).not.toBeNull();
    await act(async () => composerTrigger.click());

    const composerPanel = [...document.querySelectorAll<HTMLElement>("[data-model-chip-popup]")].at(-1)!;
    expect(composerPanel).toBeTruthy();
    expect(
      composerPanel.querySelector<HTMLButtonElement>(`button[aria-label="Remove ${pickedModel.name} from favorites"]`),
    ).not.toBeNull();

    const favoritesTab = composerPanel.querySelector<HTMLButtonElement>('button[aria-label="Favorites"]')!;
    expect(favoritesTab).not.toBeNull();
    await act(async () => favoritesTab.click());
    expect(composerPanel.querySelector<HTMLElement>('[data-model-section="favorites"]')?.textContent).toContain(pickedModel.name);
    client.close();
  }, 15_000);

  it("P1-2: GeneralSettingsScreen accepts optional renderModelPicker slot override", async () => {
    const { client } = await createConnectedHost();
    const ScreenWithSlot = GeneralSettingsScreen as React.ComponentType<{
      renderModelPicker: (props: { selection: { instanceId: string; model: string }; disabled: boolean }) => React.ReactNode;
    }>;
    const container = mountCustomTree(
      client,
      createElement(ScreenWithSlot, {
        renderModelPicker: ({ selection, disabled }) =>
          createElement("button", { type: "button", "data-custom-picker": "", disabled }, `${selection.instanceId}/${selection.model}`),
      }),
    );
    await flushMacrotasks();

    const customBtn = container.querySelector<HTMLButtonElement>("button[data-custom-picker]");
    expect(customBtn?.textContent).toBe(
      `${DEFAULT_HOST_SETTINGS.textGenerationModelSelection.instanceId}/${DEFAULT_HOST_SETTINGS.textGenerationModelSelection.model}`,
    );
    expect(customBtn?.disabled).toBe(false);
    client.close();
  }, 15_000);
});
