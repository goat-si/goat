import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import type { LiveActivityLayout } from "expo-widgets";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  PlatformColor: (...names: Array<string>) => ({ semantic: names }),
}));

vi.mock("@expo/ui/swift-ui", () => ({
  HStack: "HStack",
  Image: "Image",
  Spacer: "Spacer",
  Text: "Text",
  VStack: "VStack",
  ZStack: "ZStack",
}));

vi.mock("@expo/ui/swift-ui/modifiers", () => {
  const modifier = (value: unknown) => value;
  return {
    accessibilityElement: modifier,
    accessibilityLabel: modifier,
    activityBackgroundTint: modifier,
    font: modifier,
    foregroundStyle: modifier,
    frame: modifier,
    layoutPriority: modifier,
    lineLimit: modifier,
    minimumScaleFactor: modifier,
    padding: modifier,
    resizable: modifier,
    widgetURL: modifier,
  };
});

// Hand back the layout function so the test can render it with a chosen environment.
vi.mock("expo-widgets", () => ({
  createLiveActivity: (_name: string, layout: unknown) => layout,
}));

import AgentActivity, {
  type AgentActivityProps,
  type AgentActivityRowProps,
} from "./AgentActivity";

const render = AgentActivity as unknown as (
  props: AgentActivityProps,
  environment: unknown,
) => LiveActivityLayout;

function row(overrides: Partial<AgentActivityRowProps>): AgentActivityRowProps {
  return {
    environmentId: "env-1",
    threadId: "thread-1",
    projectTitle: "Project",
    threadTitle: "Thread",
    modelTitle: "Model",
    phase: "running",
    status: "Working",
    updatedAt: "2026-01-01T00:00:00.000Z",
    deepLink: "/threads/env-1/thread-1",
    ...overrides,
  };
}

describe("AgentActivity", () => {
  it("drops the agent count from the expanded Dynamic Island once the activity is stale", () => {
    const layout = render(
      {
        title: "Agents",
        subtitle: "",
        activeCount: 2,
        updatedAt: "2026-01-01T00:00:00.000Z",
        activities: [row({}), row({ threadId: "thread-2", phase: "starting" })],
      },
      {
        colorScheme: "dark",
        isLuminanceReduced: false,
        isLiquidGlassAvailable: false,
        isStale: true,
        widgetRenderingMode: "fullColor",
      },
    );
    const expandedLeading = JSON.stringify(layout.expandedLeading);
    expect(expandedLeading).not.toContain('"children":"2"');
    expect(expandedLeading).toContain('"children":"Out of date"');
  });

  it("emits goat2:// widget URLs and never goat:// across Live Activity regions", () => {
    const layout = render(
      {
        title: "Agents",
        subtitle: "",
        activeCount: 1,
        updatedAt: "2026-01-01T00:00:00.000Z",
        activities: [row({})],
      },
      {
        colorScheme: "dark",
        isLuminanceReduced: false,
        isLiquidGlassAvailable: false,
        isStale: false,
        widgetRenderingMode: "fullColor",
      },
    );

    const regions = [
      layout.banner,
      layout.compactLeading,
      layout.compactTrailing,
      layout.minimal,
      layout.expandedBottom,
    ];
    for (const region of regions) {
      const serialized = JSON.stringify(region);
      expect(serialized).toContain("goat2://threads/env-1/thread-1");
      expect(serialized).not.toContain("goat://");
    }
    expect(JSON.stringify(layout)).not.toContain("goat://");
  });

  it("contains zero raw hex color literals and uses semantic/hierarchical styles", () => {
    const source = readFileSync(fileURLToPath(new URL("./AgentActivity.tsx", import.meta.url)), "utf8");
    expect(source).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
    expect(source).not.toMatch(/rgba?\s*\(/);
  });

  it("orders waiting_for_approval ahead of waiting_for_input, failed, and running", () => {
    const layout = render(
      {
        title: "Agents",
        subtitle: "",
        activeCount: 3,
        updatedAt: "2026-12-11T00:00:00.000Z",
        activities: [
          row({ threadId: "t-run", threadTitle: "Running", phase: "running", status: "Working" }),
          row({ threadId: "t-input", threadTitle: "Need input", phase: "waiting_for_input", status: "Input" }),
          row({ threadId: "t-approval", threadTitle: "Need approval", phase: "waiting_for_approval", status: "Approval" }),
        ],
      },
      {
        colorScheme: "dark",
        isLuminanceReduced: false,
        isLiquidGlassAvailable: false,
        isStale: false,
        widgetRenderingMode: "fullColor",
      },
    );

    expect(JSON.stringify(layout.compactTrailing)).toContain('"children":"Approval"');
    expect(JSON.stringify(layout.expandedTrailing)).toContain("Approval");
    const expandedBottom = JSON.stringify(layout.expandedBottom);
    expect(expandedBottom.indexOf("Need approval")).toBeLessThan(expandedBottom.indexOf("Need input"));
    expect(expandedBottom.indexOf("Need input")).toBeLessThan(expandedBottom.indexOf("Running"));
  });

  it("collapses accents to hierarchical secondary under reduced luminance", () => {
    const layout = render(
      {
        title: "Agents",
        subtitle: "",
        activeCount: 1,
        updatedAt: "2026-12-11T00:00:00.000Z",
        activities: [
          row({ threadId: "t-approval", phase: "waiting_for_approval", status: "Approval" }),
        ],
      },
      {
        colorScheme: "dark",
        isLuminanceReduced: true,
        isLiquidGlassAvailable: false,
        isStale: false,
        widgetRenderingMode: "fullColor",
      },
    );

    const compactTrailing = JSON.stringify(layout.compactTrailing);
    expect(compactTrailing).toContain('"style":"secondary"');
    expect(compactTrailing).not.toContain("systemOrange");
  });
});
