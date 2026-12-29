import { afterEach, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { formatBytes as formatLibraryBytes } from "../slot-features/bot-inspector/libraryItems.ts";
import { formatAttachmentSize } from "./attachmentUpload.ts";
import { formatBytes } from "./formatBytes.ts";

afterEach(() => setWebLocaleForTest(null));

it("writes a size with the decimal sign of the interface language", async () => {
  const size = 18.6 * 1024 ** 3;
  expect(formatBytes(size)).toBe("18.6 GB");
  for (const [locale, text] of [["de", "18,6 GB"], ["es", "18,6 GB"], ["fr", "18,6 GB"], ["pt-BR", "18,6 GB"], ["ru", "18,6 GB"], ["ja", "18.6 GB"], ["ko", "18.6 GB"], ["zh", "18.6 GB"]] as const) {
    await loadWebLocale(locale);
    setWebLocaleForTest(locale);
    expect(formatBytes(size), locale).toBe(text);
    expect(formatBytes(512), locale).toBe("512 B");
  }
});

it("returns an empty string for negative or non-finite values", () => {
  expect(formatBytes(-1)).toBe("");
  expect(formatBytes(Number.NaN)).toBe("");
  expect(formatBytes(Number.POSITIVE_INFINITY)).toBe("");
});

it("preserves GOAT 1 attachment size rounding and unit boundaries", async () => {
  await loadWebLocale("fr");
  setWebLocaleForTest("fr");
  expect([
    formatAttachmentSize(0),
    formatAttachmentSize(1),
    formatAttachmentSize(1_025),
    formatAttachmentSize(1023.5 * 1024),
    formatAttachmentSize(10.4 * 1024 * 1024),
    formatAttachmentSize(10.5 * 1024 * 1024),
    formatAttachmentSize(20 * 1024 * 1024),
    formatAttachmentSize(1_500 * 1024 * 1024),
  ]).toEqual(["0 bytes", "1 KB", "2 KB", "1.0 MB", "10.4 MB", "10.5 MB", "20.0 MB", "1500.0 MB"]);
});

it("preserves bot library compact formatting including >=10 MB decimals", async () => {
  await loadWebLocale("fr");
  setWebLocaleForTest("fr");
  expect([
    formatLibraryBytes(-1),
    formatLibraryBytes(512),
    formatLibraryBytes(2048),
    formatLibraryBytes(50 * 1024),
    formatLibraryBytes(3 * 1024 * 1024),
    formatLibraryBytes(12.3 * 1024 * 1024),
    formatLibraryBytes(1_500 * 1024 * 1024),
  ]).toEqual(["", "512 B", "2.0 KB", "50 KB", "3.0 MB", "12.3 MB", "1500.0 MB"]);
});
