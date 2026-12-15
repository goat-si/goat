import { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import { EnvironmentId } from "@goat2/contracts";
import { hashSource } from "generaltranslation/id";
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

import { SafeGTContext, fallbackTranslate } from "../../i18n/safeGT";
import ko from "../../i18n/translations/ko.json";
import { SettingsAccountRouteScreen } from "./SettingsAccountRouteScreen";

const state = vi.hoisted(() => ({
  environments: [] as ReturnType<typeof presentation>[],
  focused: true,
  platform: { OS: "ios" },
  fetch: vi.fn(),
}));

vi.mock("../../state/environments", () => ({ useEnvironments: () => state }));
vi.mock("../../connection/penHttpTunnel", () => ({
  PEN_HTTP_HOST: "pen.invalid",
  penAwareFetch: state.fetch,
}));
vi.mock("../../connection/environment-owned-data-cleanup", () => ({
  layerEnvironmentOwnedDataCleanup: {},
}));
vi.mock("../../lib/runtime", () => ({ runtime: { runPromise: vi.fn() } }));
vi.mock("../../state/session", () => ({
  environmentSession: { transportSessionValueAtom: vi.fn() },
}));
vi.mock("@effect/atom-react", () => ({ useAtomValue: () => ({ _tag: "None" }) }));
vi.mock("@react-navigation/native", async () => {
  const { useEffect } = await import("react");
  return {
    useNavigation: () => ({}),
    useFocusEffect: (effect: () => void | (() => void)) => {
      const focused = state.focused;
      useEffect(() => (focused ? effect() : undefined), [effect, focused]);
    },
  };
});
vi.mock("expo-clipboard", () => ({ setStringAsync: vi.fn() }));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ bottom: 0 }) }));
vi.mock("react-native", () => ({
  Platform: state.platform,
  View: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  ActivityIndicator: () => null,
  Pressable: ({
    children,
    accessibilityLabel,
    onPress,
  }: {
    children: ReactNode;
    accessibilityLabel?: string;
    onPress: () => void;
  }) => (
    <button aria-label={accessibilityLabel} onClick={onPress}>
      {children}
    </button>
  ),
}));
vi.mock("../../components/ui/Dialog", () => ({
  confirm: ({ onConfirm }: { onConfirm: () => void }) => onConfirm(),
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children: ReactNode }) => <span>{children}</span>,
}));
vi.mock("../../components/ui/ScreenScrollView", () => ({
  ScreenScrollView: ({ children }: { children: ReactNode }) => <main>{children}</main>,
}));
vi.mock("./components/SettingsScreen", () => ({
  SettingsScreen: ({ children, title }: { children: ReactNode; title: string }) => (
    <>
      <h1>{title}</h1>
      {children}
    </>
  ),
}));
vi.mock("./components/SettingsSection", () => ({
  SettingsSection: ({ children }: { children: ReactNode }) => <section>{children}</section>,
}));
vi.mock("./components/SettingsRow", () => ({ SettingsRow: Button }));
vi.mock("../../components/ui/Button", () => ({ Button }));

function Button(props: { label: string; disabled?: boolean; onPress: () => void }) {
  return (
    <button disabled={props.disabled} onClick={props.onPress}>
      {props.label}
    </button>
  );
}

function presentation(id: string, nodeId = id, phase = "connected") {
  const environmentId = EnvironmentId.make(id);
  const target = new Goat2PenConnectionTarget({
    environmentId,
    label: id,
    connectionId: id,
    nodeId,
    noisePub: "synthetic",
    phoneKeyRef: "fixture",
    relays: [],
  });
  return { environmentId, label: id, entry: { target }, connection: { phase } };
}

function translate(source: string, vars?: Readonly<Record<string, unknown>>) {
  const key = hashSource({ source, dataFormat: "ICU" });
  return fallbackTranslate(ko[key as keyof typeof ko], vars);
}

function signedIn(name: string) {
  return Response.json({
    authenticated: true,
    status: "signed_in",
    account: { accountId: "account-" + name, displayName: name, provider: "apple", email: null },
    earlyAccess: { status: "earlyAccess", tier: "free", relayAllowed: true },
    meshBound: true,
  });
}

let container: HTMLDivElement;
let root: Root;
const sessions = vi.fn(() => Promise.resolve(Response.json({ sessions: [] })));
const requests: Array<{ target: Goat2PenConnectionTarget; respond: (response: Response) => void }> =
  [];

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  container = document.createElement("div");
  root = createRoot(container);
  state.focused = true;
  state.platform.OS = "ios";
  requests.length = 0;
  sessions.mockClear();
  state.fetch.mockImplementation((url: string, _init, _fetch, { target }) => {
    if (url.endsWith("/api/account/web-sessions")) return sessions();
    const anonymous = { authenticated: false, status: "anonymous", meshBound: false };
    if (url.endsWith("/api/account/logout")) return Promise.resolve(Response.json(anonymous));
    if (url.endsWith("/api/account/unbind"))
      return Promise.resolve(Response.json({ status: anonymous }));
    if (!url.endsWith("/api/account/status")) throw new Error("Unexpected endpoint");
    return new Promise<Response>((respond) => requests.push({ target, respond }));
  });
});

afterEach(() => act(() => root.unmount()));

async function render(...environments: ReturnType<typeof presentation>[]) {
  state.environments = environments;
  await act(async () => {
    root.render(
      <SafeGTContext value={translate}>
        <SettingsAccountRouteScreen />
      </SafeGTContext>,
    );
  });
}

async function reply(index: number, response: Response) {
  const request = requests[index];
  if (!request) throw new Error("Missing account status request " + index);
  await act(async () => request.respond(response));
}

it("loads once as presentations refresh, then reloads when the Pen target changes", async () => {
  await render();
  expect(container.textContent).toContain("페어링된 기기가 연결되지 않음");
  expect(requests).toHaveLength(0);
  const first = presentation("one");
  await render(first);
  expect(container.querySelector("h1")?.textContent).toBe("계정");
  expect(container.textContent).toContain("계정 상태 확인 중…");
  await render({ ...first }, presentation("two", "two", "connecting"));
  expect(requests).toHaveLength(1);
  const replacement = presentation("one", "replacement");
  await render(replacement);
  expect(requests.map((request) => request.target)).toEqual([
    first.entry.target,
    replacement.entry.target,
  ]);
  await reply(1, signedIn("현재 사용자"));
  await reply(0, signedIn("이전 사용자"));
  expect(container.textContent).toContain("현재 사용자");
  expect(container.textContent).not.toContain("이전 사용자");
});

it.each(["ios", "android"])(
  "%s ignores the previous machine's failure but preserves a current failure and retry",
  async (platform) => {
    state.platform.OS = platform;
    const a = presentation("old-" + platform);
    const b = presentation("new-" + platform, "new", "connecting");
    await render(a, b);
    await render(
      { ...a, connection: { phase: "disconnected" } },
      { ...b, connection: { phase: "connected" } },
    );
    await reply(0, Response.json({ message: "Old machine offline" }, { status: 503 }));
    expect(container.textContent).not.toContain("Old machine offline");
    expect(container.textContent).toContain("계정 상태 확인 중…");
    await reply(1, Response.json({ message: "Network request failed" }, { status: 503 }));
    expect(container.textContent).toContain("계정 상태를 불러오지 못했습니다.");
    const retry = [...container.querySelectorAll("button")].find(
      (button) => button.textContent === "다시 시도",
    );
    expect(retry?.disabled).toBe(false);
    await act(async () => retry?.click());
    await reply(2, signedIn("복구됨"));
    expect(container.textContent).toContain("복구됨");
    expect(container.textContent).not.toContain("다시 시도");
  },
);

it("does not replace the reopened account with a delayed reply from before back", async () => {
  const env = presentation("reopen");
  await render(env);
  await act(async () => root.render(null));
  await render(env);
  await reply(1, signedIn("새 계정"));
  await reply(0, signedIn("이전 계정"));
  expect(container.textContent).toContain("새 계정");
  expect(container.textContent).not.toContain("이전 계정");
});

it("does not show an obsolete error after refocus", async () => {
  const env = presentation("refocus");
  await render(env);
  state.focused = false;
  await render(env);
  state.focused = true;
  await render(env);
  await reply(1, signedIn("현재 계정"));
  await reply(0, Response.json({ message: "Old request failed" }, { status: 503 }));
  expect(container.textContent).toContain("현재 계정");
  expect(container.textContent).not.toContain("Old request failed");
});

it("keeps the current request across equivalent Korean translator updates", async () => {
  const env = presentation("locale");
  await render(env);
  await act(async () => {
    root.render(
      <SafeGTContext value={(source, vars) => translate(source, vars)}>
        <SettingsAccountRouteScreen />
      </SafeGTContext>,
    );
  });
  expect(requests).toHaveLength(1);
  await reply(0, signedIn("번역"));
  expect(container.textContent).toContain("번역");
  await render(env);
  expect(requests).toHaveLength(1);
  expect(sessions).toHaveBeenCalledTimes(1);
});

it("lists sessions once on warm reopen and discards the previous identity's delayed error", async () => {
  const env = presentation("warm");
  await render(env);
  await reply(0, signedIn("첫번째"));
  expect(sessions).toHaveBeenCalledTimes(1);
  await act(async () => root.render(null));
  const pending = Promise.withResolvers<Response>();
  sessions.mockReturnValueOnce(pending.promise);
  await render(env);
  expect(sessions).toHaveBeenCalledTimes(2);
  await reply(1, signedIn("두번째"));
  expect(sessions).toHaveBeenCalledTimes(3);
  await act(async () =>
    pending.resolve(Response.json({ message: "Old sessions failed" }, { status: 503 })),
  );
  expect(container.textContent).toContain("두번째");
  expect(container.textContent).not.toContain("Old sessions failed");
});

it.each(["로그아웃", "계정에서 메시 연결 해제"])(
  "does not restore an old profile after %s",
  async (label) => {
    const env = presentation("action-" + label);
    await render(env);
    await reply(0, signedIn("이전 프로필"));
    await act(async () => root.render(null));
    await render(env);
    const action = [...container.querySelectorAll("button")].find(
      (button) => button.textContent === label,
    );
    expect(action?.disabled).toBe(false);
    await act(async () => action?.click());
    expect(container.textContent).toContain("로그인 안 됨");
    await reply(1, signedIn("이전 프로필"));
    expect(container.textContent).toContain("로그인 안 됨");
    expect(container.textContent).not.toContain("이전 프로필");
  },
);

it("does not let a cached session list failure overwrite a successful refocus", async () => {
  const env = presentation("sessions");
  const pending = Promise.withResolvers<Response>();
  sessions.mockReturnValueOnce(pending.promise);
  await render(env);
  await reply(0, signedIn("사용자"));
  state.focused = false;
  await render(env);
  state.focused = true;
  await render(env);
  await reply(1, signedIn("사용자"));
  expect(sessions).toHaveBeenCalledTimes(2);
  await act(async () =>
    pending.resolve(Response.json({ message: "Stale session failure" }, { status: 503 })),
  );
  expect(container.textContent).not.toContain("Stale session failure");
});

it("reloads after a machine reconnects even when the target object is unchanged", async () => {
  const env = presentation("reconnect", "same", "connecting");
  await render(env);
  await reply(0, Response.json({ message: "Offline" }, { status: 503 }));
  expect(container.textContent).toContain("Offline");
  await render({ ...env, connection: { phase: "connected" } });
  await reply(1, signedIn("다시 연결"));
  expect(container.textContent).toContain("다시 연결");
  expect(container.textContent).not.toContain("Offline");
});

it.each([
  { all: false, status: "revoked" },
  { all: true, status: "revoked" },
  { all: false, status: "pending_revoke" },
  { all: true, status: "pending_revoke" },
])("keeps $status (all=$all) when an older refocus list arrives", async ({ all, status }) => {
  const env = presentation("revoke-" + status + "-" + String(all));
  const rows = ["first", "second"].map((sessionId) => ({
    sessionId,
    origin: "https://" + sessionId + ".invalid",
    approverPhoneId: "phone",
    createdAt: "2026-12-15T00:00:00Z",
    expiresAt: "2026-12-15T02:00:00Z",
    lastActiveAt: "2026-12-15T01:00:00Z",
    connected: true,
  }));
  const pending = Promise.withResolvers<Response>();
  sessions
    .mockResolvedValueOnce(Response.json({ sessions: rows }))
    .mockReturnValueOnce(pending.promise);
  await render(env);
  await reply(0, signedIn("사용자"));
  state.focused = false;
  await render(env);
  state.focused = true;
  await render(env);
  await reply(1, signedIn("사용자"));
  expect(sessions).toHaveBeenCalledTimes(2);

  const label = all ? "모두 철회" : "https://first.invalid 세션 철회";
  const revoke = container.querySelector<HTMLButtonElement>('button[aria-label="' + label + '"]');
  expect(revoke).not.toBeNull();
  state.fetch.mockResolvedValueOnce(
    Response.json({ revoked: true, status, penAcknowledged: status === "revoked" }),
  );
  await act(async () => revoke?.click());
  expect(state.fetch).toHaveBeenLastCalledWith(
    "http://pen.invalid/api/account/web-sessions/revoke",
    expect.objectContaining({
      method: "POST",
      body: JSON.stringify(all ? { all: true } : { sessionId: "first" }),
    }),
    expect.any(Function),
    { target: env.entry.target },
  );

  const checkResult = () => {
    if (status === "pending_revoke") {
      expect(container.textContent).toContain("철회가 대기열에 추가됨");
      expect(container.textContent).toContain("https://first.invalid");
    } else {
      expect(container.textContent).not.toContain("https://first.invalid");
      if (all) expect(container.textContent).toContain("활성화된 임시 웹 세션이 없습니다.");
      else expect(container.textContent).toContain("https://second.invalid");
    }
  };
  checkResult();
  await act(async () => pending.resolve(Response.json({ sessions: rows })));
  checkResult();
});
