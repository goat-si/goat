// @vitest-environment jsdom
// P15-2: a pasted-text chip says what its body will do when the message goes: nothing extra while its upload is live or
// starting, "Sent inline" when it has no upload (failed, or uploads unavailable here) and fits in one message, and "Too
// large to send inline" when it does not.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { COMPOSER_PASTE_MAX_INPUT_CHARS } from "@goat2/client";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index";
import ko from "../i18n/translations/ko.ts";
import type { ComposerUploadItem } from "../useComposerAttachmentUploads.ts";
import { createLargePasteChip, type LargePasteChip } from "./largePaste";
import { LargePasteStrip } from "./LargePasteStrip";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => setWebLocaleForTest(null));

function upload(status: ComposerUploadItem["status"], chip: LargePasteChip, extra: Partial<ComposerUploadItem> = {}): ComposerUploadItem {
  return { id: "up-" + chip.id, type: "file", name: chip.fileName, mimeType: "text/plain;charset=utf-8", sizeBytes: chip.byteLength, status, pasteChipId: chip.id, ...extra };
}

function render(props: { readonly pastes: ReadonlyArray<LargePasteChip>; readonly uploadItems?: ReadonlyArray<ComposerUploadItem>; readonly uploadsAvailable?: boolean }) {
  const view = document.createElement("div");
  document.body.appendChild(view);
  const root = createRoot(view);
  act(() => root.render(<LargePasteStrip {...props} onRemove={() => {}} onRetryUpload={() => {}} />));
  return { view, done: () => { act(() => root.unmount()); view.remove(); } };
}

const chip = createLargePasteChip("alpha\n".repeat(30), { id: "p1" });
const badge = (view: HTMLElement) => view.querySelector<HTMLElement>('[data-large-paste-sent-inline="p1"]');

it("says Sent inline for a failed upload, keeps Retry, and names the failure in its hint", () => {
  setWebLocaleForTest("en");
  const { view, done } = render({ pastes: [chip], uploadItems: [upload("failed", chip, { reason: "Network timeout", retryable: true })], uploadsAvailable: true });
  expect(badge(view)?.textContent).toBe("Sent inline");
  expect(view.querySelector('[data-large-paste-retry="p1"]')).not.toBeNull();
  expect(view.querySelector("[data-large-paste-inline-too-large]")).toBeNull();
  expect(badge(view)?.getAttribute("aria-description")).toBe("The upload failed (Network timeout), so this text goes inside the message.");
  done();
});

it("says Sent inline for a chip with no upload only while uploads are unavailable", () => {
  setWebLocaleForTest("en");
  const offline = render({ pastes: [chip], uploadsAvailable: false });
  expect(badge(offline.view)?.textContent).toBe("Sent inline");
  offline.done();
  // Uploads available: the composer starts this chip's upload (useThreadComposerState), nothing to say yet.
  const online = render({ pastes: [chip], uploadsAvailable: true });
  expect(badge(online.view)).toBeNull();
  online.done();
  for (const status of ["uploading", "ready"] as const) {
    const live = render({ pastes: [chip], uploadItems: [upload(status, chip, { progress: 0.5 })], uploadsAvailable: true });
    expect(badge(live.view)).toBeNull();
    live.done();
  }
});

it("says Too large to send inline when the body alone passes the message limit", () => {
  setWebLocaleForTest("en");
  const huge = createLargePasteChip("z".repeat(COMPOSER_PASTE_MAX_INPUT_CHARS + 1), { id: "p1" });
  const { view, done } = render({ pastes: [huge], uploadItems: [upload("failed", huge, { reason: "offline", retryable: true })], uploadsAvailable: true });
  expect(badge(view)).toBeNull();
  expect(view.querySelector('[data-large-paste-inline-too-large="p1"]')?.textContent).toBe("Too large to send inline");
  expect(view.querySelector('[data-large-paste-retry="p1"]')).not.toBeNull();
  done();
});

it("follows the language", async () => {
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
  const { view, done } = render({ pastes: [chip], uploadsAvailable: false });
  expect(badge(view)?.textContent).toBe(ko["composer.pastedTextSentInline"]);
  act(() => view.querySelector<HTMLButtonElement>('[data-large-paste-chip="p1"] button[aria-expanded]')?.click());
  expect(view.querySelector('[data-large-paste-open="p1"]')?.textContent).toBe(ko["composer.pastedTextOpen"]);
  done();
});
