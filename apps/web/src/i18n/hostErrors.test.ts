import { describe, expect, it } from "vitest";
import { localizeHostError } from "./hostErrors";

describe("host error presentation", () => {
  it("preserves English and unrecognized host messages byte for byte", () => {
    for (const message of [
      "Lost the connection to the host before it answered.",
      "This thread may have started. Check the sidebar for it. This draft cannot be started again, but you can start a different draft. Request key: req-42",
      "This host runs an older GOAT 2; update it to use remote Files, terminal and Git on Mac.",
      "Mac did not answer in 1 s.",
      "Mac did not answer in 4 s.",
      "Host returned an unexpected fleet_update_apply response.",
      "A server-specific message.",
      "toString",
      "__proto__",
    ]) expect(localizeHostError(message, "en")).toBe(message);
  });
});

it("does not translate an unrelated server timeout that resembles a remote git timeout", async () => {
  const { loadWebLocale } = await import("./index");
  await loadWebLocale("ko");
  const original = "The server did not answer in 4 s.";
  expect(localizeHostError(original, "ko")).toBe(original);
});

it("translates remote git timeout only for the supplied machine identity", async () => {
  const { loadWebLocale } = await import("./index");
  const ko = (await import("./translations/ko.ts")).default;
  await loadWebLocale("ko");
  const original = "Studio did not answer in 4 s.";
  expect(localizeHostError(original, "ko", { remoteMachineName: "Studio" })).toBe(
    ko["hostError.machineTimeoutOther"].replace("{machine}", "Studio").replace("{seconds}", "4"),
  );
  expect(localizeHostError(original, "ko", { remoteMachineName: "Other" })).toBe(original);
  expect(localizeHostError("Studio did not answer in 04 s.", "ko", { remoteMachineName: "Studio" })).toBe("Studio did not answer in 04 s.");
});

it("strips Electron IPC remote-method prefixes before localizing known or returning unknown errors", async () => {
  const { loadWebLocale } = await import("./index");
  const ko = (await import("./translations/ko.ts")).default;
  await loadWebLocale("ko");

  const wrappedKnown =
    "Error invoking remote method 'desktop:host-command': Error: Not connected to the host.";
  expect(localizeHostError(wrappedKnown, "ko")).toBe(ko["context.offline"]);

  const wrappedUnknown =
    "Error invoking remote method 'desktop:open-path': Error: Permission denied for /tmp/demo";
  expect(localizeHostError(wrappedUnknown, "en")).toBe("Permission denied for /tmp/demo");
});
