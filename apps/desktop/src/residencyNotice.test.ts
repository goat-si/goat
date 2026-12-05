import { setDesktopUiStrings } from "./i18n/desktopText.ts";
import assert from "node:assert/strict";
import { describe, test } from "node:test";
import {
  DEFAULT_RESIDENCY_NOTICE_STATE,
  FIRST_CLOSE_NOTICE_TEXT,
  QUIT_CONFIRM_ACTION,
  QUIT_KEEP_BACKGROUND_ACTION,
  decideActiveRunQuitPrompt,
  decideWindowCloseResidency,
  markFirstCloseNoticeShown,
  normalizeResidencyLocale,
  resolveQuitChoice,
  setResidencyEnabled,
} from "./residencyNotice.ts";

describe("normalizeResidencyLocale", () => {
  test("normalizes supported locale variants and defaults unsupported ones to en", () => {
    assert.equal(normalizeResidencyLocale(), "en");
    assert.equal(normalizeResidencyLocale(null), "en");
    assert.equal(normalizeResidencyLocale(""), "en");
    assert.equal(normalizeResidencyLocale("en"), "en");
    assert.equal(normalizeResidencyLocale("en-US"), "en");
    assert.equal(normalizeResidencyLocale("ja-JP"), "ja");
    assert.equal(normalizeResidencyLocale("ko"), "ko");
    assert.equal(normalizeResidencyLocale("KO"), "ko");
    assert.equal(normalizeResidencyLocale("ko-KR"), "ko");
    assert.equal(normalizeResidencyLocale(" ko_KR "), "ko");
  });
});

describe("decideWindowCloseResidency", () => {
  test("hides to menu bar and shows the one-time notice on first close when residency is enabled", () => {
    const decision = decideWindowCloseResidency({
      residencyEnabled: true,
      firstCloseNoticeShown: false,
      hostOwnedLive: true,
    });

    assert.deepEqual(decision, {
      action: "hide_to_menu_bar",
      keepHostAlive: true,
      showFirstCloseNotice: true,
      noticeText: FIRST_CLOSE_NOTICE_TEXT,
    });
  });

  test("hides to menu bar without repeating the notice once firstCloseNoticeShown is true", () => {
    const decision = decideWindowCloseResidency({
      residencyEnabled: true,
      firstCloseNoticeShown: true,
      hostOwnedLive: false,
    });

    assert.deepEqual(decision, {
      action: "hide_to_menu_bar",
      keepHostAlive: true,
      showFirstCloseNotice: false,
      noticeText: FIRST_CLOSE_NOTICE_TEXT,
    });
  });

  test("closes the window normally without notice when residency is disabled", () => {
    const decision = decideWindowCloseResidency({
      residencyEnabled: false,
      firstCloseNoticeShown: false,
      hostOwnedLive: true,
    });

    assert.deepEqual(decision, {
      action: "close_window",
      keepHostAlive: false,
      showFirstCloseNotice: false,
      noticeText: null,
    });
  });

  test("uses the active native catalog for the first-close notice", () => {
    setDesktopUiStrings({ locale: "ko", strings: { residencyNotice: "GOAT가 메뉴 막대에서 계속 실행 중이에요 · 설정에서 변경" } });
    const koFromInput = decideWindowCloseResidency({
      residencyEnabled: true,
      firstCloseNoticeShown: false,
      hostOwnedLive: true,
      locale: "ko-KR",
    });
    assert.deepEqual(koFromInput, {
      action: "hide_to_menu_bar",
      keepHostAlive: true,
      showFirstCloseNotice: true,
      noticeText: "GOAT가 메뉴 막대에서 계속 실행 중이에요 · 설정에서 변경",
    });

    const koFromArg = decideWindowCloseResidency(
      {
        residencyEnabled: true,
        firstCloseNoticeShown: false,
        hostOwnedLive: true,
      },
      "ko",
    );
    assert.equal(
      koFromArg.noticeText,
      "GOAT가 메뉴 막대에서 계속 실행 중이에요 · 설정에서 변경",
    );

    setDesktopUiStrings({ locale: "en", strings: {} });
    const enFallback = decideWindowCloseResidency({
      residencyEnabled: true,
      firstCloseNoticeShown: false,
      hostOwnedLive: true,
      locale: "fr-FR",
    });
    assert.equal(enFallback.noticeText, FIRST_CLOSE_NOTICE_TEXT);
  });
});

describe("decideActiveRunQuitPrompt", () => {
  test("prompts with singular copy when 1 run is active during explicit quit on owned live host", () => {
    const decision = decideActiveRunQuitPrompt({
      activeRunCount: 1,
      isExplicitQuit: true,
      hostOwnedLive: true,
    });

    assert.deepEqual(decision, {
      shouldPrompt: true,
      activeRunCount: 1,
      title: "1 run will stop",
      primaryAction: QUIT_KEEP_BACKGROUND_ACTION,
      destructiveAction: QUIT_CONFIRM_ACTION,
    });
  });

  test("prompts with plural copy when multiple runs are active", () => {
    const decision = decideActiveRunQuitPrompt({
      activeRunCount: 4,
      isExplicitQuit: true,
      hostOwnedLive: true,
    });

    assert.deepEqual(decision, {
      shouldPrompt: true,
      activeRunCount: 4,
      title: "4 runs will stop",
      primaryAction: QUIT_KEEP_BACKGROUND_ACTION,
      destructiveAction: QUIT_CONFIRM_ACTION,
    });
  });

  test("prompts fail-safe when activeRunCount is null on explicit quit with owned live host", () => {
    const decision = decideActiveRunQuitPrompt({
      activeRunCount: null,
      isExplicitQuit: true,
      hostOwnedLive: true,
    });

    assert.deepEqual(decision, {
      shouldPrompt: true,
      activeRunCount: null,
      title: "Active runs may stop",
      primaryAction: QUIT_KEEP_BACKGROUND_ACTION,
      destructiveAction: QUIT_CONFIRM_ACTION,
    });
  });

  test("does not prompt when activeRunCount is confirmed zero", () => {
    assert.deepEqual(
      decideActiveRunQuitPrompt({
        activeRunCount: 0,
        isExplicitQuit: true,
        hostOwnedLive: true,
      }),
      { shouldPrompt: false, action: "quit" },
    );
  });

  test("does not prompt when quit is not explicit or host is not owned and live", () => {
    assert.deepEqual(
      decideActiveRunQuitPrompt({
        activeRunCount: 3,
        isExplicitQuit: false,
        hostOwnedLive: true,
      }),
      { shouldPrompt: false, action: "quit" },
    );

    assert.deepEqual(
      decideActiveRunQuitPrompt({
        activeRunCount: 3,
        isExplicitQuit: true,
        hostOwnedLive: false,
      }),
      { shouldPrompt: false, action: "quit" },
    );

    assert.deepEqual(
      decideActiveRunQuitPrompt({
        activeRunCount: null,
        isExplicitQuit: true,
        hostOwnedLive: false,
      }),
      { shouldPrompt: false, action: "quit" },
    );
  });

  test("treats negative or non-finite counts as unknown fail-safe prompts", () => {
    assert.deepEqual(
      decideActiveRunQuitPrompt({
        activeRunCount: -1,
        isExplicitQuit: true,
        hostOwnedLive: true,
      }),
      {
        shouldPrompt: true,
        activeRunCount: null,
        title: "Active runs may stop",
        primaryAction: QUIT_KEEP_BACKGROUND_ACTION,
        destructiveAction: QUIT_CONFIRM_ACTION,
      },
    );

    assert.deepEqual(
      decideActiveRunQuitPrompt({
        activeRunCount: Number.NaN,
        isExplicitQuit: true,
        hostOwnedLive: true,
      }),
      {
        shouldPrompt: true,
        activeRunCount: null,
        title: "Active runs may stop",
        primaryAction: QUIT_KEEP_BACKGROUND_ACTION,
        destructiveAction: QUIT_CONFIRM_ACTION,
      },
    );
  });

  test("uses the active native catalog for 1, many, and unknown counts", () => {
    setDesktopUiStrings({ locale: "ko", strings: { residencyQuitOne: "실행 중인 작업 1개가 중단돼요", residencyQuitOther: "실행 중인 작업 {count}개가 중단돼요", residencyQuitUnknown: "실행 중인 작업이 중단될 수 있어요", residencyKeep: "백그라운드에서 계속 실행", residencyQuit: "종료" } });
    assert.deepEqual(
      decideActiveRunQuitPrompt({
        activeRunCount: 1,
        isExplicitQuit: true,
        hostOwnedLive: true,
        locale: "ko",
      }),
      {
        shouldPrompt: true,
        activeRunCount: 1,
        title: "실행 중인 작업 1개가 중단돼요",
        primaryAction: "백그라운드에서 계속 실행",
        destructiveAction: "종료",
      },
    );

    assert.deepEqual(
      decideActiveRunQuitPrompt(
        {
          activeRunCount: 3,
          isExplicitQuit: true,
          hostOwnedLive: true,
        },
        "ko-KR",
      ),
      {
        shouldPrompt: true,
        activeRunCount: 3,
        title: "실행 중인 작업 3개가 중단돼요",
        primaryAction: "백그라운드에서 계속 실행",
        destructiveAction: "종료",
      },
    );

    assert.deepEqual(
      decideActiveRunQuitPrompt({
        activeRunCount: null,
        isExplicitQuit: true,
        hostOwnedLive: true,
        locale: "ko",
      }),
      {
        shouldPrompt: true,
        activeRunCount: null,
        title: "실행 중인 작업이 중단될 수 있어요",
        primaryAction: "백그라운드에서 계속 실행",
        destructiveAction: "종료",
      },
    );

    setDesktopUiStrings({ locale: "en", strings: {} });
    assert.deepEqual(
      decideActiveRunQuitPrompt({
        activeRunCount: 2,
        isExplicitQuit: true,
        hostOwnedLive: true,
        locale: "en-US",
      }),
      {
        shouldPrompt: true,
        activeRunCount: 2,
        title: "2 runs will stop",
        primaryAction: QUIT_KEEP_BACKGROUND_ACTION,
        destructiveAction: QUIT_CONFIRM_ACTION,
      },
    );
  });
});

describe("residency state transitions and quit choice resolution", () => {
  test("DEFAULT_RESIDENCY_NOTICE_STATE starts enabled with notice unshown", () => {
    assert.deepEqual(DEFAULT_RESIDENCY_NOTICE_STATE, {
      residencyEnabled: true,
      firstCloseNoticeShown: false,
    });
  });

  test("markFirstCloseNoticeShown transitions immutably and is idempotent", () => {
    const initial = DEFAULT_RESIDENCY_NOTICE_STATE;
    const shown = markFirstCloseNoticeShown(initial);

    assert.notEqual(shown, initial);
    assert.equal(initial.firstCloseNoticeShown, false);
    assert.equal(shown.firstCloseNoticeShown, true);
    assert.equal(markFirstCloseNoticeShown(shown), shown);
  });

  test("setResidencyEnabled transitions immutably and preserves reference on no-op", () => {
    const initial = DEFAULT_RESIDENCY_NOTICE_STATE;
    assert.equal(setResidencyEnabled(initial, true), initial);

    const disabled = setResidencyEnabled(initial, false);
    assert.notEqual(disabled, initial);
    assert.equal(disabled.residencyEnabled, false);
    assert.equal(initial.residencyEnabled, true);
  });

  test("resolveQuitChoice maps each dialog outcome cleanly", () => {
    assert.deepEqual(resolveQuitChoice("keep_running_in_background"), {
      action: "hide_to_menu_bar",
      stopHost: false,
      quitApp: false,
    });

    assert.deepEqual(resolveQuitChoice("quit"), {
      action: "quit_and_stop",
      stopHost: true,
      quitApp: true,
    });

    assert.deepEqual(resolveQuitChoice("cancel"), {
      action: "stay_open",
      stopHost: false,
      quitApp: false,
    });
  });
});
