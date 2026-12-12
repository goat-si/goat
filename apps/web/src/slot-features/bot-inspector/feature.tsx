// Bot Inspector's feature module (P15-10): the bot chat's right panel, in the workspace's thread.sidePanel slot.
import type { WebFeatureModule } from "../../feature-sdk/slots.ts";
import { BotInspector } from "./BotInspector.tsx";

const feature: WebFeatureModule = { slots: { "thread.sidePanel": BotInspector } };

export default feature;
