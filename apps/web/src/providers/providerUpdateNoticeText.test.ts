import { formatProviderUpdateRequiredNotice } from "@goat2/client/runtime/providerUpdateRequiredModels";
import { expect, it } from "vitest";
import { providerUpdateNoticeText } from "./providerUpdateNoticeText.ts";

type Provider = Parameters<typeof formatProviderUpdateRequiredNotice>[0];
const provider = (names: readonly string[], versionAdvisory: unknown = null) => ({
  driver: "claudeAgent",
  updateRequiredModels: names.map((name) => ({ slug: name.toLowerCase(), name, minVersion: "2.4.0" })),
  versionAdvisory,
}) as unknown as Provider;

it.each([
  ["an update", provider(["Opus", "Sonnet", "Haiku"])],
  ["an old Homebrew cask", provider(["Opus"], { latestVersion: "2.3.0", updateCommand: "brew upgrade --cask claude-code" })],
  ["an install that cannot reach the version", provider(["Opus", "Sonnet"], { latestVersion: "2.3.0", updateCommand: null })],
])("says %s in Korean and leaves the English sentence as it is", (_name, snapshot) => {
  const notice = formatProviderUpdateRequiredNotice(snapshot)!;
  expect(providerUpdateNoticeText(notice, "en")).toBe(notice);
  const korean = providerUpdateNoticeText(notice, "ko");
  expect(korean).toMatch(/v2\.4\.0 이상/);
  expect(korean).not.toMatch(/Update|Using|requires|newer| and /);
});
