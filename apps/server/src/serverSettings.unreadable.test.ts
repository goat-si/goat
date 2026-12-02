import * as NodeServices from "@goat/shared/testing/nodeServicesWithCrypto";
import { assert, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";

import * as ServerConfig from "./config.ts";
import * as ServerSettingsModule from "./serverSettings.ts";
import { layerServerSettings } from "./serverSettingsLayers.testkit.ts";

it.effect("keeps auto-settle off while settings.json cannot be parsed", () =>
  Effect.gen(function* () {
    const serverConfig = yield* ServerConfig.ServerConfig;
    const fileSystem = yield* FileSystem.FileSystem;
    const serverSettings = yield* ServerSettingsModule.ServerSettingsService;
    yield* fileSystem.writeFileString(serverConfig.settingsPath, '{"sidebarAutoSettleOnMerge": f');
    yield* serverSettings.start;

    const settings = yield* serverSettings.getSettings;
    assert.isNull(settings.sidebarAutoSettleAfterDays);
    assert.isFalse(settings.sidebarAutoSettleOnMerge);
  }).pipe(Effect.provide(layerServerSettings().pipe(Layer.provideMerge(NodeServices.layer)))),
);
