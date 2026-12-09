import { DESKTOP_TEXT_EN, setDesktopUiStrings } from "./i18n/desktopText.ts";
import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { decideWindowCloseResidency, markFirstCloseNoticeShown, type ResidencyNoticeState } from "./residencyNotice.ts";

const FIRST_CLOSE_NOTICE_TEXT = DESKTOP_TEXT_EN.residencyNotice;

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

describe("residency state transitions", () => {
  test("markFirstCloseNoticeShown transitions immutably and is idempotent", () => {
    const initial: ResidencyNoticeState = { residencyEnabled: true, firstCloseNoticeShown: false };
    const shown = markFirstCloseNoticeShown(initial);

    assert.notEqual(shown, initial);
    assert.equal(initial.firstCloseNoticeShown, false);
    assert.equal(shown.firstCloseNoticeShown, true);
    assert.equal(markFirstCloseNoticeShown(shown), shown);
  });
});
