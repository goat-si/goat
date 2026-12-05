// @vitest-environment jsdom
import { hashSource } from "generaltranslation/id";
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import en from "../../i18n/translations/en.json";
import ko from "../../i18n/translations/ko.json";

const mocks = vi.hoisted(() => ({
  gt: ((source: string) => source) as (source: string) => string,
}));

vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));
vi.mock("@effect/atom-react", () => ({
  useAtomValue: () => ({ _tag: "Success", value: {}, waiting: false }),
  useAtomSet: () => vi.fn(),
}));
vi.mock("effect/reactivity", () => ({
  AsyncResult: { isSuccess: (result: { _tag: string }) => result._tag === "Success" },
}));
vi.mock("../../state/project-grouping", () => ({
  mobileProjectGroupingModePatch: (mode: string) => ({ mode }),
  resolveMobileProjectGroupingSettings: () => ({ sidebarProjectGroupingMode: "repository" }),
}));
vi.mock("../../state/preferences", () => ({
  mobilePreferencesAtom: Symbol("preferences"),
  updateMobilePreferencesAtom: Symbol("update"),
}));
vi.mock("../../components/ui/ScreenScrollView", () => ({
  ScreenScrollView: (props: { children?: ReactNode }) => <main>{props.children}</main>,
}));
vi.mock("./components/SettingsScreen", () => ({
  SettingsScreen: (props: { title: string; children?: ReactNode }) => (
    <>
      <h1>{props.title}</h1>
      {props.children}
    </>
  ),
}));
vi.mock("./components/SettingsSection", () => ({
  SettingsSection: (props: { title?: string; children?: ReactNode }) => (
    <section>
      {props.title ? <h2>{props.title}</h2> : null}
      {props.children}
    </section>
  ),
}));
vi.mock("./components/SettingsChoiceRow", () => ({
  SettingsChoiceRow: (props: { label: string; description?: string; selected: boolean }) => (
    <button type="button" aria-pressed={props.selected}>
      <span>{props.label}</span>
      <span>{props.description}</span>
    </button>
  ),
}));
vi.mock("../../i18n/I18nProvider", () => ({ useGT: () => mocks.gt }));

import { SettingsProjectGroupingRouteScreen } from "./SettingsProjectGroupingRouteScreen";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const translate = (catalog: Record<string, string>) => (source: string) =>
  catalog[hashSource({ source, dataFormat: "ICU" })] ?? `[missing: ${source}]`;

let container: HTMLDivElement;
let root: Root;

describe("Project grouping page", () => {
  beforeEach(() => {
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });
  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  it("is titled like the Settings row that opens it and says it once", () => {
    mocks.gt = translate(en);
    act(() => root.render(<SettingsProjectGroupingRouteScreen />));
    expect(container.querySelector("h1")?.textContent).toBe("Project grouping");
    expect(container.querySelectorAll("h2")).toHaveLength(0);
    expect([...container.querySelectorAll("button")].map((row) => row.textContent)).toEqual([
      "Group by repositoryMatching repositories appear as one project.",
      "Group by repository pathKeep monorepo paths separate.",
      "Keep separateShow every workspace as its own project.",
    ]);
  });

  it("reads in Korean when the app is in Korean", () => {
    mocks.gt = translate(ko);
    act(() => root.render(<SettingsProjectGroupingRouteScreen />));
    expect(container.textContent).not.toContain("[missing:");
    expect(container.querySelector("h1")?.textContent).toBe("프로젝트 묶기");
  });
});
