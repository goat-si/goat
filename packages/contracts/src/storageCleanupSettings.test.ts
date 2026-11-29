import * as Schema from "effect/Schema";
import { expect, it } from "vite-plus/test";

import { ServerSettings } from "./settings.ts";

it("defaults to seven-day history archiving and retains explicit archive settings", () => {
  const decode = Schema.decodeUnknownSync(ServerSettings);
  expect(decode({}).storageCleanup).toMatchObject({
    historyArchiveAfterDays: 7,
    historyArchiveDeleteAfterDays: null,
  });
  for (const historyArchiveAfterDays of [30, null]) {
    expect(
      decode({ storageCleanup: { historyArchiveAfterDays, historyArchiveDeleteAfterDays: 90 } })
        .storageCleanup,
    ).toMatchObject({ historyArchiveAfterDays, historyArchiveDeleteAfterDays: 90 });
  }
});
