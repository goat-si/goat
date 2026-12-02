// @v1/surfaces/usage: lazy subpath for lifted v1 Usage dashboard screen, typed against surfaces-usage.types.ts.
import type * as Api from "./surfaces-usage.types.ts";
import { V1UsageScreen as UsageScreen } from "./usage/V1UsageScreen.tsx";

export const V1UsageScreen: typeof Api.V1UsageScreen = UsageScreen;
