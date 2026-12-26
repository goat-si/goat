// @vitest-environment jsdom
// GeneralSettingsScreen component integration: sections, Korean copy, live host toggles, loading states, and the
// text generation model picker (helpers and snooze persistence are in generalSettings.test.tsx).
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { beforeAll, describe, expect, it, vi } from "vitest";
import { ModelPicker as DeferredModelPicker } from "./providers/deferredModelPicker.ts";
import { RegistryContext } from "@effect/atom-react";
import { DEFAULT_SNOOZE_PRESETS } from "@goat2/contracts";
import type { HostSettings } from "@goat2/contracts-rs";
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
import { installGeneralSettingsTestHooks, setMountedCleanup, unmountMounted, flushMacrotasks, createConnectedHost, ManualTransport, mountScreen } from "./__tests__/generalSettingsKit.ts";

installGeneralSettingsTestHooks();

beforeAll(() => DeferredModelPicker.preload()); // The picker panel is its own chunk: loaded first, as the idle preload does.
describe("GeneralSettingsScreen component integration", () => {
  it("renders Korean snooze previews in General settings", async () => {
    setWebLocaleForTest("ko");
    updateSnoozeSettings({ snoozePresets: [
      { kind: "at", day: "tomorrow", time: "09:00" },
    ] });
    const container = mountScreen(null);
    expect(container.querySelector('[role="group"][aria-label="' + ko["settings.general.snooze.optionGroupAria"].replace("{index}", "1") + '"] .ml-auto .text-foreground')?.textContent).toBe(ko["common.generalSnoozeWhenTomorrow"]);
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
    const toggle = container.querySelector<HTMLElement>('[role="switch"][aria-label="Keep awake while agents work"]');
    expect(toggle?.getAttribute("aria-disabled")).not.toBe("true");
    expect(toggle?.getAttribute("aria-checked")).toBe("true");
    await act(async () => toggle!.click());
    await flushMacrotasks();
    expect(fake.received).toContainEqual(expect.objectContaining({ type: "update_settings", keepAwakeWhileAgentsWork: false }));
    expect(toggle?.getAttribute("aria-checked")).toBe("false");
    // Display keep-awake switch disables automatically when keep-awake is turned off.
    const displayToggle = container.querySelector<HTMLElement>('[role="switch"][aria-label="Keep display awake while active"]');
    expect(displayToggle?.getAttribute("aria-disabled")).toBe("true");
    // Re-enable keep-awake, then toggle keepAwakeDisplay on.
    await act(async () => toggle!.click());
    await flushMacrotasks();
    expect(displayToggle?.getAttribute("aria-disabled")).not.toBe("true");
    expect(displayToggle?.getAttribute("aria-checked")).toBe("false");
    await act(async () => displayToggle!.click());
    await flushMacrotasks();
    expect(fake.received).toContainEqual(expect.objectContaining({ type: "update_settings", keepAwakeDisplay: true }));
    expect(displayToggle?.getAttribute("aria-checked")).toBe("true");
    client.close();
  });
  it("renders all sections and honest local-only disclosures for unwired client preferences", async () => {
    const { client } = await createConnectedHost();
    const container = mountScreen(client);
    await flushMacrotasks();
    const headings = [...container.querySelectorAll("h2")].map((el) => el.textContent?.trim());
    expect(headings).toEqual([
      "General",
      "New work",
      "Composer",
      "Snooze",
      "Usage limits",
      "Text generation",
      "Confirmations",
    ]);
    expect(container.textContent).toContain("Tool calls in chat");
    // Composer preferences are wired live and dead single-row collapse toggle is removed (DECISIONS 3ac19063e90).
    expect(container.textContent).not.toContain("awaiting composer runtime wiring");
    expect(container.querySelector('[aria-label="Collapse composer on scroll"]')).toBeNull();
    expect(container.textContent).not.toContain("Collapse composer on scroll");
    // Schema/storage field stays intact for backwards compatibility with saved settings.
    expect(typeof getClientSettings().composerCollapseOnScroll).toBe("boolean");
    // Snooze and usage-limit settings are the host's now (C5-32): no local-only notice.
    expect(container.textContent).not.toContain("Saved locally on this device. Applied live");
    expect(container.textContent).not.toContain("not yet wired to the host runtime");
    // Confirmations notice stays user-facing without internal wiring metacopy.
    expect(container.textContent).not.toContain("awaiting sidebar and desktop shell wiring");
    expect(container.textContent).not.toContain("awaiting desktop shell wiring");
    expect(container.textContent).toContain(
      "Saved locally on this device. Quit shortcut behavior applies in the desktop app.",
    );
    client.close();
  }, 15_000);

  it("localizes GeneralSettingsScreen headings, controls, and notices in Korean", async () => {
    setWebLocaleForTest("ko");
    const { client } = await createConnectedHost();
    const container = mountScreen(client);
    await flushMacrotasks();

    const headings = [...container.querySelectorAll("h2")].map((el) => el.textContent?.trim());
    expect(headings).toEqual([
      "일반",
      "새 작업",
      "입력창",
      "다시 알림",
      "사용량 한도",
      "텍스트 생성",
      "확인 창",
    ]);
    expect(container.textContent).toContain("시간 표시 형식");
    expect(container.textContent).toContain(
      "이 기기에서 실행 중인 작업이 있으면 유휴 절전 모드로 들어가지 않아요. 노트북 덮개를 닫으면 절전 모드로 들어갈 수 있어요.",
    );
    expect(container.textContent).toContain("슬래시 메뉴에 스킬 표시");
    expect(container.textContent).toContain("항목 추가");
    expect(container.textContent).toContain("이 기기에 저장돼요. 종료 단축키 동작은 데스크톱 앱에서 적용돼요.");
    expect(container.querySelector('textarea[aria-label="스레드 제목 지침"]')).not.toBeNull();
    expect(container.textContent).toContain("커밋과 Pull Request 작성");
    expect(container.textContent).toContain("Pull Request 템플릿 따르기");
    client.close();
  }, 15_000);

  it("keeps title and commit instructions in work while the page is away, and never saves them over newer ones", async () => {
    const { fake, client } = await createConnectedHost();
    await act(async () => { await client.command({ type: "update_settings", sourceControlWritingStyle: "custom" } as Parameters<HostClient["command"]>[0]); });
    const open = async () => { unmountMounted(); const container = mountScreen(client); await flushMacrotasks(); return container; };
    let container = await open();
    const field = (label: string) => container.querySelector<HTMLTextAreaElement>('textarea[aria-label="' + label + '"]')!;
    const type = (label: string, text: string) => act(async () => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(field(label), text);
      field(label).dispatchEvent(new Event("input", { bubbles: true }));
    });
    const labels = ["Thread title instructions", [...container.querySelectorAll("textarea")].map((el) => el.getAttribute("aria-label")!).find((label) => label !== "Thread title instructions")!];
    for (const label of labels) await type(label, "Half a rule");
    container = await open();
    for (const label of labels) expect(field(label).value).toBe("Half a rule");
    await act(async () => { await client.command({ type: "update_settings", threadTitleInstructions: "Theirs" } as Parameters<HostClient["command"]>[0]); });
    await flushMacrotasks();
    const saves = () => fake.received.filter((f) => f.type === "update_settings" && f.threadTitleInstructions !== undefined).length;
    const before = saves();
    await act(async () => { field(labels[0]!).focus(); field(labels[0]!).blur(); });
    await flushMacrotasks();
    expect(saves()).toBe(before);
    expect(field(labels[0]!).value).toBe("Half a rule");
    await act(async () => [...container.querySelectorAll<HTMLButtonElement>("[data-kept-text-changed] button")].find((b) => b.textContent === "Use the new version")!.click());
    expect(field(labels[0]!).value).toBe("Theirs");
    client.close();
  });

  it("wires live HostSettings toggles and threadTitleInstructions blur/reset to update_settings", async () => {
    const { fake, client } = await createConnectedHost();
    const container = mountScreen(client);
    await flushMacrotasks();

    // 1. newWorktreesStartFromOrigin moved to Projects & Git (no duplicate in GeneralSettingsScreen)
    expect(
      container.querySelector('[role="switch"][aria-label="Start new worktrees from remote by default"]'),
    ).toBeNull();

    // 2. Edit threadTitleInstructions and blur -> sends trimmed value via update_settings
    const textarea = container.querySelector<HTMLTextAreaElement>(
      'textarea[aria-label="Thread title instructions"]',
    );
    expect(textarea).not.toBeNull();
    const nativeSetter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;

    await act(async () => {
      textarea!.focus();
      nativeSetter.call(textarea, "  Prefix with area name.  ");
      textarea!.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      textarea!.blur();
    });
    await flushMacrotasks();

    const titleFrames = fake.received.filter(
      (f): f is Extract<typeof f, { type: "update_settings" }> =>
        f.type === "update_settings" && f.threadTitleInstructions !== undefined,
    );
    expect(titleFrames.at(-1)?.threadTitleInstructions).toBe("Prefix with area name.");

    // 3. Over-limit instructions show inline alert and do not dispatch update_settings
    const countBeforeOverflow = titleFrames.length;
    await act(async () => {
      textarea!.focus();
      nativeSetter.call(textarea, "z".repeat(THREAD_TITLE_INSTRUCTIONS_MAX_UTF16 + 5));
      textarea!.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      textarea!.blur();
    });
    await flushMacrotasks();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("4096");
    const countAfterOverflow = fake.received.filter(
      (f) => f.type === "update_settings" && "threadTitleInstructions" in f && f.threadTitleInstructions !== undefined,
    ).length;
    expect(countAfterOverflow).toBe(countBeforeOverflow);

    // 4. Text generation model displays live HostSettings model
    const modelTrigger = container.querySelector<HTMLElement>(
      `button[aria-label="Text generation model: ${DEFAULT_HOST_SETTINGS.textGenerationModelSelection.model}"]`,
    );
    expect(modelTrigger).not.toBeNull();

    const templates = container.querySelector<HTMLElement>('[role="switch"][aria-label="Follow pull request templates"]');
    expect(templates).not.toBeNull();
    await act(async () => { templates!.click(); });
    await flushMacrotasks();
    expect(fake.received).toContainEqual(expect.objectContaining({ type: "update_settings", followChangeRequestTemplates: false }));

    const finalConfirm = container.querySelector<HTMLElement>('[role="switch"][aria-label="Final confirmation before external actions"]');
    expect(finalConfirm).not.toBeNull();
    expect(finalConfirm?.getAttribute("aria-checked")).toBe("false");
    await act(async () => { finalConfirm!.click(); });
    await flushMacrotasks();
    expect(fake.received).toContainEqual(expect.objectContaining({ type: "update_settings", finalConfirm: true }));

    client.close();
  }, 15_000);

  it("P1-1: disables host controls while loading, on disconnected HostClient, and when null client", async () => {
    // 1. Null client -> unavailable
    const c1 = mountScreen(null);
    expect(
      c1.querySelector<HTMLElement>('[role="switch"][aria-label="Follow pull request templates"]')?.getAttribute("aria-disabled"),
    ).toBe("true");
    expect(c1.querySelector<HTMLTextAreaElement>('textarea[aria-label="Thread title instructions"]')?.disabled).toBe(true);
    expect(c1.textContent).toContain("Host settings are not available on this connection.");
    unmountMounted();

    // 2. Non-null HostClient in loading state (open socket, waiting for first settings frame) -> disabled with Loading message
    const tLoading = new ManualTransport("open");
    const loadingClient = new HostClient(tLoading, { outbox: memoryStorage(), cache: null, demo: null });
    const c2 = mountScreen(loadingClient);
    expect(
      c2.querySelector<HTMLElement>('[role="switch"][aria-label="Follow pull request templates"]')?.getAttribute("aria-disabled"),
    ).toBe("true");
    expect(c2.querySelector<HTMLTextAreaElement>('textarea[aria-label="Thread title instructions"]')?.disabled).toBe(true);
    expect(c2.textContent).toContain("Loading host settings…");
    expect(c2.textContent).not.toContain("Host settings are not available on this connection.");

    // First settings frame arrives -> controls become enabled
    act(() => {
      tLoading.emit({
        type: "settings",
        subId: tLoading.lastSettingsSubId()!,
        settings: DEFAULT_HOST_SETTINGS,
      });
    });
    expect(c2.querySelector<HTMLTextAreaElement>('textarea[aria-label="Thread title instructions"]')?.disabled).toBe(false);

    // 3. Disconnected non-null HostClient -> disabled with unavailable message
    act(() => {
      tLoading.setState("closed");
    });
    await flushMacrotasks(30);
    expect(c2.querySelector<HTMLTextAreaElement>('textarea[aria-label="Thread title instructions"]')?.disabled).toBe(true);
    expect(c2.textContent).toContain("Host settings are not available on this connection.");
    loadingClient.close();
  }, 15_000);

  it("P1-1: ThreadTitleInstructionsRow Reset suppresses blur-save race and preserves draft when reset fails", async () => {
    const transport = new ManualTransport("open");
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const container = mountScreen(client);
    const subId = transport.lastSettingsSubId()!;

    act(() => {
      transport.emit({
        type: "settings",
        subId,
        settings: { ...DEFAULT_HOST_SETTINGS, threadTitleInstructions: "Existing rule" },
      });
    });

    const textarea = container.querySelector<HTMLTextAreaElement>(
      'textarea[aria-label="Thread title instructions"]',
    )!;
    const nativeSetter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;

    // User focuses textarea and types a new draft, then presses Reset button (mousedown + click).
    await act(async () => {
      textarea.focus();
      nativeSetter.call(textarea, "Unsaved draft edit");
      textarea.dispatchEvent(new Event("input", { bubbles: true }));
    });

    const resetBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Reset thread title instructions to default"]',
    )!;
    expect(resetBtn).not.toBeNull();

    // Mousedown on Reset must be prevented so textarea does not blur-save "Unsaved draft edit" before click.
    const mouseDown = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
    act(() => {
      resetBtn.dispatchEvent(mouseDown);
    });
    expect(mouseDown.defaultPrevented).toBe(true);

    // Click Reset, then fail the host command -> draft must NOT be wiped to blank!
    act(() => {
      resetBtn.click();
    });
    const resetReq1 = transport.sent.findLast(
      (f): f is Extract<ClientFrame, { type: "update_settings" }> => f.type === "update_settings",
    )!;
    expect(resetReq1.threadTitleInstructions).toBe("");

    await act(async () => {
      transport.emit({
        type: "command_result",
        reqId: resetReq1.reqId,
        ok: false,
        error: { code: "internal", reason: "internal", message: "disk full", retryable: true },
      } as CommandResult);
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(textarea.value).toBe("Unsaved draft edit");
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("disk full");

    // Click Reset again and succeed -> textarea clears cleanly to "".
    act(() => {
      resetBtn.click();
    });
    const resetReq2 = transport.sent.findLast(
      (f): f is Extract<ClientFrame, { type: "update_settings" }> => f.type === "update_settings",
    )!;
    expect(resetReq2.threadTitleInstructions).toBe("");
    await act(async () => {
      transport.emit({ type: "command_result", reqId: resetReq2.reqId, ok: true, value: {} } as CommandResult);
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(textarea.value).toBe("");

    client.close();
  }, 15_000);

  it("persists Composer, Confirmations, and Snooze settings changes, and toasts when the host refuses a save", async () => {
    const { client } = await createConnectedHost();
    const container = mountScreen(client);
    await flushMacrotasks();

    // Composer switch: Rich text composer
    const richTextSwitch = container.querySelector<HTMLElement>(
      '[role="switch"][aria-label="Rich text composer"]',
    );
    expect(richTextSwitch?.getAttribute("aria-checked")).toBe("true");
    await act(async () => {
      richTextSwitch!.click();
      await Promise.resolve();
    });
    expect(getClientSettings().composerRichTextEnabled).toBe(false);

    // Confirmations switch: Confirm thread unpinning
    const unpinSwitch = container.querySelector<HTMLElement>(
      '[role="switch"][aria-label="Confirm thread unpinning"]',
    );
    expect(unpinSwitch?.getAttribute("aria-checked")).toBe("false");
    await act(async () => {
      unpinSwitch!.click();
      await Promise.resolve();
    });
    expect(getClientSettings().confirmThreadUnpin).toBe(true);

    // Snooze presets: add option + reset
    const addOptionBtn = [...container.querySelectorAll<HTMLButtonElement>("button")].find((btn) =>
      btn.textContent?.includes("Add option"),
    );
    expect(addOptionBtn).not.toBeNull();
    expect(getSnoozeSettings().snoozePresets).toHaveLength(DEFAULT_SNOOZE_PRESETS.length);

    await act(async () => {
      addOptionBtn!.click();
      await Promise.resolve();
    });
    expect(getSnoozeSettings().snoozePresets).toHaveLength(DEFAULT_SNOOZE_PRESETS.length + 1);

    const resetSnoozeBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Reset snooze options to default"]',
    );
    expect(resetSnoozeBtn).not.toBeNull();
    await act(async () => {
      resetSnoozeBtn!.click();
      await Promise.resolve();
    });
    expect(getSnoozeSettings().snoozePresets).toEqual(DEFAULT_SNOOZE_PRESETS);

    // Usage limits switches: a host refusal shows the error toast and puts the host's value back.
    const toastSpy = vi.spyOn(toastManager, "add");
    __liveSnoozeHostForTests(async () => ({ ok: false, error: { code: "invalid_request", message: "denied" } }) as never);

    const autoResumeSwitch = container.querySelector<HTMLElement>(
      '[role="switch"][aria-label="Resume after usage limits"]',
    )!;
    const snoozeLimitedSwitch = container.querySelector<HTMLElement>(
      '[role="switch"][aria-label="Snooze until limits reset"]',
    )!;

    await act(async () => {
      autoResumeSwitch.click();
      await Promise.resolve();
      await Promise.resolve();
      snoozeLimitedSwitch.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(getSnoozeSettings().autoResumeLimitedThreads).toBe(false);
    expect(getSnoozeSettings().snoozeLimitedThreads).toBe(false);
    expect(toastSpy).toHaveBeenCalledWith(
      expect.objectContaining({ type: "error", title: "Setting not saved" }),
    );
    expect(toastSpy).toHaveBeenCalledTimes(2);

    __liveSnoozeHostForTests();
    await act(async () => {
      snoozeLimitedSwitch.click();
    });
    expect(getSnoozeSettings().snoozeLimitedThreads).toBe(true);

    client.close();
  }, 15_000);

  it("P1-4: SnoozePresetsRow NumberField edit + blur out of list sorts using the new committed value without reverting", async () => {
    // Start with two simple duration presets: 1 hour (60 min) and 3 hours (180 min).
    updateSnoozeSettings({
      snoozePresets: [
        { kind: "after", minutes: 60 },
        { kind: "after", minutes: 180 },
      ],
    });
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

    // Edit first preset from 1 hour -> 5 hours (300 min), then blur focus outside the snooze list.
    const nativeSetter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    await act(async () => {
      firstAmount.focus();
      nativeSetter.call(firstAmount, "5");
      firstAmount.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      outsideButton.focus();
      firstAmount.dispatchEvent(new FocusEvent("blur", { bubbles: true, relatedTarget: outsideButton }));
      await Promise.resolve();
    });
    await flushMacrotasks();

    // Must keep 300 minutes (5 hours) AND sort soonest-first: [180, 300] (never reverted to [60, 180]!).
    expect(getSnoozeSettings().snoozePresets).toEqual([
      { kind: "after", minutes: 180 },
      { kind: "after", minutes: 300 },
    ]);

    outsideButton.remove();
    client.close();
  }, 15_000);

  it("P1-2: Text generation model picker uses unified ModelChip and shares goat2.favoriteModels with composer ModelChip", async () => {
    const entries = demoProviderEntries("2026-11-30T09:00:00.000Z");
    const codex = entries.find((e) => e.instanceId === "codex")!;
    const pickedModel = codex.probe.models.find((m) => m.slug !== DEFAULT_HOST_SETTINGS.textGenerationModelSelection.model)!;
    const providerPort: HostProviderPort = {
      subscribe: (listener) => {
        listener(entries);
        return () => {};
      },
      onRefused: () => () => {},
      watchState: () => () => {},
      call: async () => undefined,
      watch: () => () => {},
      dispose: () => {},
    };

    const { fake, client } = await createConnectedHost();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        createElement(
          HostProvider,
          { value: { client, now: () => new Date("2026-11-30T09:00:00.000Z"), desktop: true, build: null } } as Parameters<typeof HostProvider>[0],
          createElement(
            ProvidersProvider,
            { port: providerPort } as unknown as React.ComponentProps<typeof ProvidersProvider>,
            createElement(
              V1I18n,
              null,
              createElement(
                RegistryContext.Provider,
                { value: appAtomRegistry },
                createElement(
                  "div",
                  null,
                  createElement(
                    "div",
                    { "data-testid": "settings-host" },
                    createElement(GeneralSettingsScreen),
                  ),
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
              ),
            ),
          ),
        ),
      );
    });
    setMountedCleanup(() => {
      act(() => root.unmount());
      container.remove();
    });
    await flushMacrotasks();

    const settingsHost = container.querySelector<HTMLElement>('[data-testid="settings-host"]')!;
    const composerHost = container.querySelector<HTMLElement>('[data-testid="composer-host"]')!;

    // 1. Open Settings > General text generation model picker (unified ModelChip)
    const settingsTrigger = settingsHost.querySelector<HTMLButtonElement>(
      `button[aria-label="Text generation model: ${DEFAULT_HOST_SETTINGS.textGenerationModelSelection.model}"]`,
    );
    expect(settingsTrigger).not.toBeNull();
    expect(settingsTrigger?.disabled).toBe(false);
    await act(async () => {
      settingsTrigger!.click();
    });

    // The picker panel renders in the shared popup root (gap G33), outside the settings host.
    const settingsPanel = document.querySelector<HTMLElement>('[data-model-panel]');
    expect(settingsPanel).not.toBeNull();

    // 2. Star a model inside Settings > General and verify goat2.favoriteModels is updated
    const starBtn = settingsPanel!.querySelector<HTMLButtonElement>(
      `button[aria-label="Add ${pickedModel.name} to favorites"]`,
    );
    expect(starBtn).not.toBeNull();
    await act(async () => {
      starBtn!.click();
    });

    const expectedFavKey = favoriteKey(codex.instanceId, pickedModel.slug);
    expect(JSON.parse(localStorage.getItem("goat2.favoriteModels") ?? "[]")).toContain(expectedFavKey);

    // 3. Pick that model in Settings > General -> sends update_settings with textGenerationModelSelection
    const modelRowBtn = [...settingsPanel!.querySelectorAll<HTMLButtonElement>("button[data-model-row]")].find(
      (btn) => btn.textContent?.trim() === pickedModel.name,
    );
    expect(modelRowBtn).not.toBeNull();
    await act(async () => {
      modelRowBtn!.click();
    });
    await flushMacrotasks();

    const modelFrames = fake.received.filter(
      (f): f is Extract<typeof f, { type: "update_settings" }> =>
        f.type === "update_settings" && f.textGenerationModelSelection !== undefined,
    );
    expect(modelFrames.at(-1)?.textGenerationModelSelection).toMatchObject({
      instanceId: codex.instanceId,
      model: pickedModel.slug,
    });

    // 4. Open composer ModelChip and verify the exact same starred model is synced in both its provider tab and Favorites tab
    const composerTrigger = composerHost.querySelector<HTMLButtonElement>(
      `button[aria-label="Composer model: ${codex.probe.models[0]!.slug}"]`,
    );
    expect(composerTrigger).not.toBeNull();
    await act(async () => {
      composerTrigger!.click();
    });

    // Each picker panel renders in the shared popup root (gap G33); the composer's is the one opened last.
    const composerPanel = [...document.querySelectorAll<HTMLElement>("[data-model-chip-popup]")].at(-1);
    expect(composerPanel).toBeTruthy();
    expect(
      composerPanel!.querySelector<HTMLButtonElement>(
        `button[aria-label="Remove ${pickedModel.name} from favorites"]`,
      ),
    ).not.toBeNull();

    // Switch to the dedicated Favorites rail tab in the single-tab picker and verify the starred model appears there.
    const favoritesTab = composerPanel!.querySelector<HTMLButtonElement>('button[aria-label="Favorites"]');
    expect(favoritesTab).not.toBeNull();
    await act(async () => {
      favoritesTab!.click();
    });
    const composerFavorites = composerPanel!.querySelector<HTMLElement>('[data-model-section="favorites"]');
    expect(composerFavorites).not.toBeNull();
    expect(composerFavorites!.textContent).toContain(pickedModel.name);

    client.close();
  }, 15_000);

  it("P1-2: GeneralSettingsScreen accepts optional renderModelPicker slot override", async () => {
    const { client } = await createConnectedHost();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(
        createElement(
          HostProvider,
          { value: { client, now: () => new Date("2026-11-30T09:00:00.000Z"), desktop: true, build: null } } as Parameters<typeof HostProvider>[0],
          createElement(
            V1I18n,
            null,
            createElement(
              RegistryContext.Provider,
              { value: appAtomRegistry },
              createElement(GeneralSettingsScreen as React.ComponentType<{ renderModelPicker: (props: { selection: { instanceId: string; model: string }; disabled: boolean }) => React.ReactNode }>, {
                renderModelPicker: ({ selection, disabled }) =>
                  createElement(
                    "button",
                    { type: "button", "data-custom-picker": "", disabled },
                    `${selection.instanceId}/${selection.model}`,
                  ),
              }),
            ),
          ),
        ),
      );
    });
    setMountedCleanup(() => {
      act(() => root.unmount());
      container.remove();
    });
    await flushMacrotasks();

    const customBtn = container.querySelector<HTMLButtonElement>("button[data-custom-picker]");
    expect(customBtn).not.toBeNull();
    expect(customBtn?.textContent).toBe(
      `${DEFAULT_HOST_SETTINGS.textGenerationModelSelection.instanceId}/${DEFAULT_HOST_SETTINGS.textGenerationModelSelection.model}`,
    );
    expect(customBtn?.disabled).toBe(false);
    client.close();
  }, 15_000);
});
