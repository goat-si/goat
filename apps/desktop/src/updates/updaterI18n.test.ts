import assert from "node:assert/strict";
import { test } from "node:test";
import { setDesktopUiStrings } from "../i18n/desktopText.ts";
import { validateFeedUrl } from "./ElectronUpdaterAdapter.ts";
import { parseSha512Hex } from "./updateIntegrity.ts";
import { describeUpdateErrorCause } from "./updateFailures.ts";

test("GOAT-authored update errors follow the selected locale and external errors stay verbatim", () => {
  const installed = setDesktopUiStrings({ locale: "ko", strings: {
    updateUrlMalformed: "업데이트 URL 형식이 올바르지 않아요.",
    updateSha512Invalid: "업데이트 매니페스트의 sha512 체크섬이 올바르지 않아요.",
  } });
  try {
    assert.equal(installed, true);
    assert.throws(() => validateFeedUrl("not a URL"), /업데이트 URL 형식이 올바르지 않아요/);
    assert.throws(() => parseSha512Hex(null), /업데이트 매니페스트의 sha512 체크섬이 올바르지 않아요/);
    assert.match(describeUpdateErrorCause(new Error("OS diagnostic")), /OS diagnostic/);
  } finally { setDesktopUiStrings({ locale: "en", strings: {} }); }
});
