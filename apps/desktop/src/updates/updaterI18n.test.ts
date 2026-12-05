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
    assert.equal(describeUpdateErrorCause(new Error("OS diagnostic")), "Error: OS diagnostic");
  } finally { setDesktopUiStrings({ locale: "en", strings: {} }); }
});

test("startup key configuration failures follow the later locale without translating OS errors", async () => {
  const { resolveDesktopReleasePublicKeys, releasePublicKeyError } = await import("./desktopUpdateBackend.ts");
  const failure = resolveDesktopReleasePublicKeys({ isPackaged: false, env: {} });
  assert.equal(failure.ok, false);
  if (failure.ok) return;
  assert.equal(setDesktopUiStrings({ locale: "ko", strings: { updateTrustedKeyNotConfigured: "신뢰할 공개 키가 없어요." } }), true);
  try {
    assert.equal(releasePublicKeyError(failure).message, "신뢰할 공개 키가 없어요.");
    assert.equal(releasePublicKeyError({ ok: false, reason: "OS diagnostic" }).message, "OS diagnostic");
  } finally { setDesktopUiStrings({ locale: "en", strings: {} }); }
});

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

test("key-file diagnostics retranslate both the template and its authored label", async () => {
  const { desktopText } = await import("../i18n/desktopText.ts");
  const { UpdateDiagnostic } = await import("./UpdateDiagnostic.ts");
  const { releasePublicKeyError } = await import("./desktopUpdateBackend.ts");
  const diagnostic = new UpdateDiagnostic("updateDiagnostic67", () => ({ v1: desktopText("updateBundledKeyLabel") }));
  const failure = { ok: false as const, reason: diagnostic.message, diagnostic };
  assert.equal(setDesktopUiStrings({ locale: "ko", strings: { updateDiagnostic67: "{v1}을 확인하지 못했어요.", updateBundledKeyLabel: "포함된 공개 키 파일" } }), true);
  try { assert.equal(releasePublicKeyError(failure).message, "포함된 공개 키 파일을 확인하지 못했어요."); }
  finally { setDesktopUiStrings({ locale: "en", strings: {} }); }
});
