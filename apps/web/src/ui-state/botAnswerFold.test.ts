// @vitest-environment jsdom
// "Fold long bot answers" is on by default on desktop/web, as on mobile (owner 2026-12-09); turning it off is kept as "0".
import { createElement } from "react";
import { renderToString } from "react-dom/server";
import { beforeEach, describe, expect, it } from "vitest";
import { FOLD_LONG_BOT_ANSWERS_KEY, readFoldLongBotAnswers, useFoldLongBotAnswers, writeFoldLongBotAnswers } from "./botAnswerFold.ts";

beforeEach(() => window.localStorage.clear());

describe("Fold long bot answers setting", () => {
  it("is on when this device never chose", () => {
    expect(window.localStorage.getItem(FOLD_LONG_BOT_ANSWERS_KEY)).toBeNull();
    expect(readFoldLongBotAnswers()).toBe(true);
  });

  it("keeps an explicit off as \"0\" and reads it back off", () => {
    expect(writeFoldLongBotAnswers(false)).toBe(true);
    expect(window.localStorage.getItem(FOLD_LONG_BOT_ANSWERS_KEY)).toBe("0");
    expect(readFoldLongBotAnswers()).toBe(false);
  });

  it("reads back on after turning it on again", () => {
    writeFoldLongBotAnswers(false);
    expect(writeFoldLongBotAnswers(true)).toBe(true);
    expect(window.localStorage.getItem(FOLD_LONG_BOT_ANSWERS_KEY)).toBe("1");
    expect(readFoldLongBotAnswers()).toBe(true);
  });

  it("renders on in a server snapshot", () => {
    function Probe() {
      return createElement("span", null, String(useFoldLongBotAnswers()));
    }
    expect(renderToString(createElement(Probe))).toBe("<span>true</span>");
  });
});
