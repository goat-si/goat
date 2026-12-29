import assert from "node:assert/strict";
import { test } from "node:test";
import { setDesktopUiStrings } from "../i18n/desktopText.ts";
import { describeUpdateErrorCause } from "./updateFailures.ts";

test("authored updater diagnostics localize before redaction without leaking details", async () => {
  const { UpdateDiagnostic } = await import("./UpdateDiagnostic.ts");
  assert.equal(setDesktopUiStrings({ locale: "ko", strings: { updateDiagnostic77: "설치 프로그램을 열지 못했어요: {v1}", updateRedactedUrl: "[URL 가림]" } }), true);
  try {
    const message = describeUpdateErrorCause(new UpdateDiagnostic("updateDiagnostic77", { v1: "https://example.invalid/private?token=do-not-print" }));
    assert.match(message, /설치 프로그램을 열지 못했어요/);
    assert.match(message, /\[URL 가림\]/);
    assert.doesNotMatch(message, /do-not-print|example\.invalid/);
  } finally { setDesktopUiStrings({ locale: "en", strings: {} }); }
});

test("redaction treats catalog replacement tokens literally", () => {
  assert.equal(setDesktopUiStrings({ locale: "ko", strings: { updateRedactedUrl: "$&", updateRedactedCredential: "$&", updateRedactedHeader: "$&" } }), true);
  try {
    const message = describeUpdateErrorCause(new Error("https://example.invalid/private Bearer token-do-not-print"));
    assert.doesNotMatch(message, /example\.invalid|token-do-not-print/);
    assert.match(message, /\$&/);
  } finally { setDesktopUiStrings({ locale: "en", strings: {} }); }
});
