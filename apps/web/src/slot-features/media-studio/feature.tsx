// Media Studio's feature module (P15-10): the Media rail destination's page, in the workspace's thread.stage slot.
import type { WebFeatureModule } from "../../feature-sdk/slots.ts";
import { MediaStudioMode } from "./MediaStudioMode.tsx";

const feature: WebFeatureModule = { slots: { "thread.stage": MediaStudioMode } };

export default feature;
