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

it("translates why Aside could not be used, with the account, version and provider", async () => {
  await (await import("./index")).loadWebLocale("ko");
  const ko = [
    "Aside is not set up on this machine yet. Open Aside, sign in and connect a provider, then check again.",
    "Aside CLI 1.26.906.1630 is too old for GOAT. Update the CLI in Aside under Settings > Developers, then check again.",
    "This Aside account is signed out. Models of connected providers still work. Sign in inside Aside to use Aside's own models.",
    "This Aside account is signed out (u0), but another account on this machine is signed in. Choose that one in Settings > Providers > Aside, or sign in to this one again. Models of connected providers still work.",
    "The ChatGPT sign-in in Aside has expired. Sign in to ChatGPT in Aside again, or choose another model.",
  ].map((message) => localizeHostError(message, "ko"));
  expect(ko).toEqual([/설정되지|설정하지|준비/, /CLI 1\.26\.906\.1630/, /계정은/, /계정 \(u0\)은/, /ChatGPT에 다시 로그인/].map((part) => expect.stringMatching(part)));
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
