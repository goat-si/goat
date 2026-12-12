import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("@expo/ui/jetpack-compose", () => ({
  Button: "Button",
  Column: "Column",
  LinearProgressIndicator: "LinearProgressIndicator",
  Row: "Row",
  Text: "Text",
  getMaterialColors: () => ({
    surface: "#fff",
    onSurface: "#000",
    onSurfaceVariant: "#666",
    surfaceVariant: "#eee",
    primary: "#00f",
    error: "#f00",
  }),
}));
vi.mock("@expo/ui/jetpack-compose/modifiers", () => {
  const modifier = (...args: Array<unknown>) => args;
  return {
    fillMaxSize: modifier,
    fillMaxWidth: modifier,
    height: modifier,
    padding: modifier,
    paddingAll: modifier,
    width: modifier,
  };
});
// Hand back the layout function so the test can render it with chosen props.
vi.mock("expo-widgets", () => ({
  createWidget: (_name: string, layout: unknown) => layout,
}));

import { SubscriptionUsage } from "./SubscriptionUsage.android";
import type { SubscriptionUsageSnapshot } from "./subscriptionUsageSnapshot";

type Element = { readonly type: unknown; readonly props: Record<string, unknown> };
const render = SubscriptionUsage as unknown as (
  props: Partial<SubscriptionUsageSnapshot>,
  environment: Record<string, unknown>,
) => Element;
const ENVIRONMENT = { colorScheme: "light", width: 250, height: 180 };

describe("SubscriptionUsage Android widget (#5653)", () => {
  it("makes the whole card open GOAT natively at the published Usage link", () => {
    const card = render(
      { url: "goat2://settings/usage?tab=limits", checkedAt: 1, providers: [] },
      ENVIRONMENT,
    );
    expect(card.type).toBe("Button");
    // expo-widgets patch: a widget Button's widgetURL becomes an activity launch, so no app process has to run.
    expect(card.props.widgetURL).toBe("goat2://settings/usage?tab=limits");
  });

  it("still opens GOAT from the layout shown before the app published anything", () => {
    const card = render({}, ENVIRONMENT);
    expect(card.type).toBe("Button");
    expect(card.props.widgetURL).toBe("");
  });
});
