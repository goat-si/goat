import type { DecisionItem } from "@goat/client-runtime/state/decision-inbox";
import { DecisionAnswerInput, EnvironmentId, ThreadId } from "@goat/contracts";
import * as Schema from "effect/Schema";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  AppTextInput: (props: {
    accessibilityLabel?: string;
    value?: string;
    editable?: boolean;
    onChangeText?: (value: string) => void;
  }) => (
    <textarea
      aria-label={props.accessibilityLabel}
      value={props.value}
      disabled={props.editable === false}
      onChange={(event) => props.onChangeText?.(event.target.value)}
    />
  ),
}));
vi.mock("../../components/ui/Button", () => ({
  Button: (props: { label: string; disabled?: boolean; onPress?: () => void }) => (
    <button type="button" disabled={props.disabled} onClick={props.onPress}>
      {props.label}
    </button>
  ),
}));

import { DecisionDurableCard } from "./DecisionDurableCard";

const decodeAnswer = Schema.decodeUnknownSync(DecisionAnswerInput);
const createdAt = "2026-10-01T00:00:00.000Z";
function decision(recommended: string | null): Extract<DecisionItem, { kind: "decision" }> {
  const ref = { environmentId: EnvironmentId.make("A"), threadId: ThreadId.make("thread") };
  return {
    id: "decision-row",
    ref,
    routing: { routedTo: "person" },
    kind: "decision",
    createdAt,
    decision: {
      id: "decision:1",
      source: "decision",
      from: { threadId: ref.threadId },
      title: "Which database?",
      context: "",
      options: [
        { id: "sqlite", label: "SQLite", consequence: "No new server" },
        { id: "pg", label: "Postgres", consequence: "Needs a server" },
      ],
      recommended,
      requiredProfile: "default",
      expiresAt: null,
      status: "open",
      answer: null,
      answeredBy: null,
      createdAt,
      updatedAt: createdAt,
      humanRequired: false,
    },
  };
}

async function renderCard(recommended: string | null, freeText = false) {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const onSubmit = vi.fn();
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(() =>
    root.render(
      <DecisionDurableCard
        item={decision(recommended)}
        draft={undefined}
        disabled={false}
        responding={false}
        freeText={freeText}
        onChange={() => {}}
        onSubmit={onSubmit}
      />,
    ),
  );
  const submit = [...container.querySelectorAll("button")].find(
    (button) => button.textContent === "Submit decision",
  )!;
  return {
    container,
    onSubmit,
    submit,
    [Symbol.asyncDispose]: async () => {
      await act(() => root.unmount());
    },
  };
}

it("submits a contract-valid answer for the recommended option without asking for a reason", async () => {
  await using card = await renderCard("sqlite");
  expect(card.submit.disabled).toBe(false);
  await act(() => card.submit.click());
  const [answer] = card.onSubmit.mock.calls[0] ?? [];
  expect(decodeAnswer(answer)).toEqual({
    id: "decision:1",
    optionId: "sqlite",
    reason: "Chose SQLite.",
  });
});

it("waits for a choice when nothing is recommended", async () => {
  await using card = await renderCard(null);
  expect(card.submit.disabled).toBe(true);
});

// Lane goat2_decision_free_text: GOAT 1's "Or write your own answer" (DecisionUserInputForm.tsx:108-129 @916b5ccc1b2)
// on a decision, when the host takes typed answers.
it("offers no answer box on a host that takes only options", async () => {
  await using card = await renderCard("sqlite");
  expect(card.container.querySelector('[aria-label="Or write your own answer"]')).toBeNull();
});

it("submits the person's own words instead of the option when the host takes them", async () => {
  await using card = await renderCard(null, true);
  const box = card.container.querySelector<HTMLTextAreaElement>('[aria-label="Or write your own answer"]')!;
  expect(box).not.toBeNull();
  expect(card.submit.disabled).toBe(true);
  const setValue = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
  await act(() => {
    setValue.call(box, "  Use DuckDB, it is embedded  ");
    box.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(card.submit.disabled).toBe(false);
  await act(() => card.submit.click());
  const [answer] = card.onSubmit.mock.calls[0] ?? [];
  expect(decodeAnswer(answer)).toEqual({
    id: "decision:1",
    text: "Use DuckDB, it is embedded",
    reason: "Chose an answer in their own words.",
  });
});


it("never carries typed words over to the next decision", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const onSubmit = vi.fn();
  const container = document.createElement("div");
  const root = createRoot(container);
  const render = (item: Extract<DecisionItem, { kind: "decision" }>) =>
    act(() =>
      root.render(
        <DecisionDurableCard
          item={item}
          draft={undefined}
          disabled={false}
          responding={false}
          freeText
          onChange={() => {}}
          onSubmit={onSubmit}
        />,
      ),
    );
  const first = decision(null);
  await render(first);
  const box = () => container.querySelector<HTMLTextAreaElement>('[aria-label="Or write your own answer"]')!;
  const setValue = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
  await act(() => {
    setValue.call(box(), "Words for the first decision");
    box().dispatchEvent(new Event("input", { bubbles: true }));
  });
  // The inbox moves on to another decision in the same card.
  const next = decision("pg");
  await render({ ...next, id: "decision-row-2", decision: { ...next.decision, id: "decision:2" } });
  expect(box().value).toBe("");
  const submit = [...container.querySelectorAll("button")].find((b) => b.textContent === "Submit decision")!;
  await act(() => submit.click());
  expect(decodeAnswer(onSubmit.mock.calls[0]?.[0])).toEqual({
    id: "decision:2",
    optionId: "pg",
    reason: "Chose Postgres.",
  });
  await act(() => root.unmount());
});

