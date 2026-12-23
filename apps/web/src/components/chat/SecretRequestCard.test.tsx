// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import * as DateTime from "effect/DateTime";
import { EnvironmentId, ThreadId, TurnItemId } from "@goat2/contracts";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { SecretRequestCard, type SecretRequestTurnItem } from "./SecretRequestCard.tsx";
import { secretRequestDraftKey, secretRequestDrafts } from "../../dock/secretRequestDraftStore.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ENV_ID = EnvironmentId.make("env-secret-test");
const THREAD_ID = ThreadId.make("thread-secret-test");
const NOW = DateTime.makeUnsafe("2026-12-02T00:00:00.000Z");

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

function mount(node: React.ReactElement): { container: HTMLDivElement; root: Root } {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(node);
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container, root };
}

function makeSecretItem(patch: Partial<SecretRequestTurnItem> = {}): SecretRequestTurnItem {
  return {
    id: TurnItemId.make("sec-item-1"),
    threadId: THREAD_ID,
    runId: null,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: 1,
    status: "pending",
    title: null,
    startedAt: NOW,
    completedAt: null,
    updatedAt: NOW,
    type: "secret_request",
    label: "API token",
    reason: "Required to publish the release artifact.",
    secretStatus: "pending",
    ...patch,
  };
}

function assertValidPasswordManagerInputsAndLabels(container: HTMLElement): void {
  const inputs = [...container.querySelectorAll<HTMLInputElement>("input")];
  expect(inputs.length).toBeGreaterThan(0);

  const ids = inputs.map((el) => el.id);
  expect(ids.every((id) => id.length > 0)).toBe(true);
  expect(new Set(ids).size).toBe(ids.length);

  for (const input of inputs) {
    expect(input.getAttribute("autocomplete")).not.toBe("off");
    expect(input.hasAttribute("data-1p-ignore")).toBe(false);
    expect(input.hasAttribute("data-lpignore")).toBe(false);
    expect(input.hasAttribute("data-bwignore")).toBe(false);
  }

  const labels = [...container.querySelectorAll<HTMLLabelElement>("label[for]")];
  expect(labels.length).toBe(inputs.length);
  const labelTargets = labels.map((label) => label.getAttribute("for") ?? "");
  expect(new Set(labelTargets).size).toBe(labelTargets.length);

  for (const label of labels) {
    const htmlFor = label.getAttribute("for");
    expect(htmlFor).toBeTruthy();
    const matched = container.querySelectorAll(`#${CSS.escape(htmlFor ?? "")}`);
    expect(matched).toHaveLength(1);
    expect(matched[0]?.tagName).toBe("INPUT");
  }
}

describe("SecretRequestCard accessibility & password manager compatibility (WCAG 3.3.8)", () => {
  it("reflects external draft changes without submitting and clears on cancellation", () => {
    const item = makeSecretItem({ id: TurnItemId.make("draft-external") });
    const key = secretRequestDraftKey(item.threadId, item.id);
    let submits = 0;
    const { container, root } = mount(
      <SecretRequestCard environmentId={ENV_ID} item={item} onSubmit={() => { submits += 1; }} />,
    );
    act(() => secretRequestDrafts.write(key, { secret: "synthetic-value", username: "", setupKey: "" }));
    expect(container.querySelector<HTMLInputElement>("input")?.value).toBe("synthetic-value");
    expect(submits).toBe(0);
    act(() => root.render(<SecretRequestCard environmentId={ENV_ID} item={{ ...item, secretStatus: "cancelled" }} />));
    expect(secretRequestDrafts.read(key).secret).toBe("");
  });
  it("allows password managers on secret, login, and card forms without blocking attributes", () => {
    const secretView = mount(
      <SecretRequestCard environmentId={ENV_ID} item={makeSecretItem()} visibility="local" />,
    );
    assertValidPasswordManagerInputsAndLabels(secretView.container);
    expect(secretView.container.querySelector("input")?.getAttribute("autocomplete")).toBe("current-password");

    const loginView = mount(
      <SecretRequestCard
        environmentId={ENV_ID}
        item={makeSecretItem({ id: TurnItemId.make("sec-login"), requestKind: "login", label: "Registry login" })}
        visibility="local"
      />,
    );
    assertValidPasswordManagerInputsAndLabels(loginView.container);
    const loginInputs = [...loginView.container.querySelectorAll<HTMLInputElement>("input")];
    expect(loginInputs[0]?.getAttribute("autocomplete")).toBe("username");
    expect(loginInputs[1]?.getAttribute("autocomplete")).toBe("current-password");
    expect(loginInputs[2]?.getAttribute("autocomplete")).toBe("one-time-code");

    const cardView = mount(
      <SecretRequestCard
        environmentId={ENV_ID}
        item={makeSecretItem({ id: TurnItemId.make("sec-card"), requestKind: "card", label: "Billing card" })}
        visibility="local"
      />,
    );
    assertValidPasswordManagerInputsAndLabels(cardView.container);
    const cardAutoCompletes = [...cardView.container.querySelectorAll<HTMLInputElement>("input")].map(
      (el) => el.getAttribute("autocomplete"),
    );
    expect(cardAutoCompletes).toEqual([
      "cc-number",
      "cc-exp-month",
      "cc-exp-year",
      "cc-csc",
      "cc-name",
    ]);
  });

  it("keeps every label htmlFor and input id unique when two cards render simultaneously", () => {
    const { container } = mount(
      <div>
        <SecretRequestCard
          environmentId={ENV_ID}
          item={makeSecretItem({ id: TurnItemId.make("sec-a"), requestKind: "login", label: "Account A" })}
          visibility="local"
        />
        <SecretRequestCard
          environmentId={ENV_ID}
          item={makeSecretItem({ id: TurnItemId.make("sec-b"), requestKind: "card", label: "Card B" })}
          visibility="local"
        />
        <SecretRequestCard
          environmentId={ENV_ID}
          item={makeSecretItem({ id: TurnItemId.make("sec-c"), label: "Token C" })}
          visibility="local"
        />
      </div>,
    );

    assertValidPasswordManagerInputsAndLabels(container);
    // 3 (login) + 5 (card) + 1 (secret) = 9 unique inputs and 9 unique matching labels.
    expect(container.querySelectorAll("input")).toHaveLength(9);
    expect(container.querySelectorAll("label[for]")).toHaveLength(9);
  });

  it("renders localized labels and controls in Korean", () => {
    setWebLocaleForTest("ko");
    const { container } = mount(
      <SecretRequestCard
        environmentId={ENV_ID}
        item={makeSecretItem({ requestKind: "login", label: "레지스트리 로그인" })}
        visibility="local"
      />,
    );
    expect(container.textContent).toContain("사용자 이름");
    expect(container.textContent).toContain("비밀번호");
    expect(container.textContent).toContain("보내기");
    expect(container.textContent).toContain("거절");
  });
});
