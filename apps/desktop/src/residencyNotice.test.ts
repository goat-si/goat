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
  resolveQuitChoice,
  setResidencyEnabled,
} from "./residencyNotice.ts";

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
