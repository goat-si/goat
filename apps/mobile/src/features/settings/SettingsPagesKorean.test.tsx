// @vitest-environment jsdom
import { formatMessage } from "generaltranslation";
import { hashSource } from "generaltranslation/id";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

import ko from "../../i18n/translations/ko.json";

// Every string these pages render, looked up in the Korean catalog; a missing one comes back marked.
const translate = (source: string, vars?: Record<string, unknown>) => {
  const translated = (ko as Record<string, string>)[hashSource({ source, dataFormat: "ICU" })];
  if (!translated) return `[missing: ${source}]`;
  return vars
    ? formatMessage(translated, { locales: "ko", variables: vars as Record<string, string | number> })
    : translated;
};

// What the Decision inbox reads: the machines chosen in the filter and the decision list answer.
const decisions = vi.hoisted(() => ({
  data: null as null | object,
  targets: [] as Array<{ environmentId: string; label: string }>,
}));

vi.mock("../../i18n/I18nProvider", () => ({ useGT: () => translate }));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => translate,
  useFormattingLocale: () => "ko",
}));
vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  Pressable: (props: { children?: ReactNode }) => <button>{props.children}</button>,
  View: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({ goBack: vi.fn() }) }));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));
vi.mock("@effect/atom-react", () => ({
  useAtomValue: () => ({ _tag: "Success", value: {}, waiting: false }),
  useAtomSet: () => vi.fn(),
}));
vi.mock("../../state/preferences", () => ({
  mobilePreferencesAtom: Symbol("preferences"),
  updateMobilePreferencesAtom: Symbol("update"),
}));
vi.mock("../../state/session", () => ({
  readEnvironmentScope: () => true,
  useEnvironmentsWithScope: () => new Set(),
}));
vi.mock("./components/SettingsMotion", () => ({
  SettingsSectionEntrance: (props: { children?: ReactNode }) => <>{props.children}</>,
}));
vi.mock("./useSettingsWriter", () => ({ useSettingsWriter: () => vi.fn() }));
vi.mock("./settings-environment-filter", () => ({
  useSettingsEnvironmentFilter: () => ({
    selectedTargets: [...decisions.targets],
    projectGroups: [],
    selectedProjectKey: null,
  }),
}));
vi.mock("../../components/ui/ScreenScrollView", () => ({
  ScreenScrollView: (props: { children?: ReactNode }) => <main>{props.children}</main>,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <p>{props.children}</p>,
}));
vi.mock("../../components/ui/Button", () => ({
  Button: (props: { label: string }) => <button type="button">{props.label}</button>,
}));
vi.mock("../../components/ui/AndroidScreenHeader", () => ({ AndroidScreenHeader: () => null }));
vi.mock("../../native/StackHeader", () => ({
  NativeStackScreenOptions: (props: { options: { title?: string } }) =>
    props.options.title ? <h1>{props.options.title}</h1> : null,
}));
vi.mock("./components/SettingsScreen", () => ({
  SettingsScreen: (props: { title: string; children?: ReactNode }) => (
    <>
      <h1>{props.title}</h1>
      {props.children}
    </>
  ),
}));
vi.mock("./components/SettingsEnvironmentFilterHeader", () => ({
  SettingsEnvironmentFilterHeader: () => null,
  AndroidSettingsEnvironmentFilter: () => null,
}));
vi.mock("./components/AutoSettleDaysField", () => ({ AutoSettleDaysField: () => null }));
vi.mock("./components/SettingsProjectOverridesSection", () => ({
  SettingsProjectOverridesSection: () => null,
}));
vi.mock("./components/SettingsSection", () => ({
  SettingsSection: (props: { title?: string; footer?: string; children?: ReactNode }) => (
    <section>
      {props.title ? <h2>{props.title}</h2> : null}
      {props.children}
      {props.footer ? <p>{props.footer}</p> : null}
    </section>
  ),
}));
const { Row } = vi.hoisted(() => ({
  Row: (props: { label: string; description?: string; subtitle?: string }) =>
    `${props.label}${props.description ?? props.subtitle ?? ""}`,
}));
vi.mock("./components/SettingsChoiceRow", () => ({ SettingsChoiceRow: Row }));
vi.mock("../../components/ui/ListChoiceRow", () => ({ ListChoiceRow: Row }));
vi.mock("./components/SettingsSwitchRow", () => ({ SettingsSwitchRow: Row }));
vi.mock("../../state/query", () => ({
  useEnvironmentQuery: () => ({ data: decisions.data, error: null, isPending: false, refresh: () => {} }),
}));
vi.mock("../../state/server", () => ({ serverEnvironment: { decisionItems: () => null } }));
// The Keyboard page's host prompt suggestions switch stays hidden with no computer connected.
vi.mock("../agent-awareness/hostNotificationSettingsReader", () => ({
  callGoat2NotificationsCommand: Symbol("notifications"),
}));
vi.mock("../../state/execution-machine/useExecutionMachine", () => ({
  useExecutionMachine: () => ({
    primary: "studio",
    localName: "스튜디오",
    localNodeId: "studio",
    hubNodeId: null,
    machines: [],
    settings: { defaultExecutionMachine: "last", canWrite: true },
  }),
}));
vi.mock("../../state/environments", () => ({
  useEnvironments: () => ({ environments: [], presentationById: new Map() }),
}));
vi.mock("../../state/goatBotHomeEnvironment", () => ({
  mobileGoatBotHomeEnvironmentIdAtom: Symbol("home"),
}));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => vi.fn() }));
vi.mock("../../state/use-remote-environment-registry", () => ({
  useSavedRemoteConnections: () => ({ savedConnectionsById: {} }),
}));

import { HostExecutionMachineSetting } from "./HostExecutionMachineSetting";
import { SettingsDecisionInboxRouteScreen } from "./SettingsDecisionInboxRouteScreen";
import { SettingsFollowUpRouteScreen } from "./SettingsFollowUpRouteScreen";
import { SettingsKeyboardRouteScreen } from "./SettingsKeyboardRouteScreen";
import { SettingsThreadsRouteScreen } from "./SettingsThreadsRouteScreen";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

function korean(page: () => ReactNode) {
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() => root.render(<>{page()}</>));
  const text = container.textContent ?? "";
  const title = container.querySelector("h1")?.textContent ?? null;
  act(() => root.unmount());
  return { text, title };
}

describe("Settings pages read in Korean", () => {
  it("names the default machine and Last used on the host settings page", () => {
    const screen = korean(() => <HostExecutionMachineSetting />);
    expect(korean(() => <SettingsKeyboardRouteScreen />).text).not.toContain("기본 실행 기기");
    expect(screen.text).toContain("기본 실행 기기");
    expect(screen.text).toContain("마지막으로 쓴 기기");
  });
  it.each([
    ["Thread behavior", () => <SettingsThreadsRouteScreen />, "스레드 동작", ["New threads", "Working section", "Tool calls"]],
    ["Follow-ups", () => <SettingsFollowUpRouteScreen />, "후속 메시지", ["Queue", "Steer", "Long-press"]],
    ["Keyboard", () => <SettingsKeyboardRouteScreen />, "키보드", ["Return key", "Send message", "hardware keyboard"]],
    ["Decision inbox", () => <SettingsDecisionInboxRouteScreen />, "결정 요청함", ["Pair a machine", "decisions"]],
  ])("%s has a Korean title and no English left", (_name, page, title, english) => {
    const screen = korean(page);
    expect(screen.title).toBe(title);
    expect(screen.text).not.toContain("[missing:");
    for (const word of english) expect(screen.text).not.toContain(word);
  });
});

describe("Decision inbox with a connected machine reads in Korean", () => {
  it.each([
    ["loading", null],
    ["empty", { items: [], unavailableHosts: [], truncated: true }],
    [
      "populated item",
      {
        items: [
          {
            id: "dec-1",
            source: "decision",
            title: "배포 승인",
            context: "프로덕션 반영",
            from: { host: "studio", environmentId: "env" },
            status: "answered",
            requiredProfile: "maintainer",
            humanRequired: true,
            options: [{ id: "ship", label: "지금 배포", consequence: "즉시 반영" }],
            recommended: "ship",
            answer: "ship",
            answeredBy: "jun",
            answeredByLabel: "Jun",
            expiresAt: "2026-12-09T00:00:00.000Z",
          },
        ],
        unavailableHosts: [],
        truncated: false,
      },
    ],
  ])("%s", (_state, data) => {
    decisions.targets = [{ environmentId: "env", label: "Studio" }];
    decisions.data = data;
    try {
      const screen = korean(() => <SettingsDecisionInboxRouteScreen />);
      expect(screen.text).not.toContain("[missing:");
      expect(screen.text).not.toMatch(
        /Refresh|Loading|decisions|Show answered|Human response required|\(recommended\)|Answered:|Expires/,
      );
      if (_state === "populated item") {
        expect(screen.text).toContain("응답됨");
        expect(screen.text).toContain("사람의 응답 필요");
        expect(screen.text).toContain("지금 배포 (권장)");
        expect(screen.text).toContain("응답: 지금 배포");
        expect(screen.text).toContain("만료:");
      }
    } finally {
      decisions.targets = [];
      decisions.data = null;
    }
  });
});
