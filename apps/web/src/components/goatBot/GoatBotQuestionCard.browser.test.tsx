import { GTProvider } from "gt-react";
import chinese from "../../i18n/translations/zh.json";
import type { GoatBotRow } from "@goat/client-runtime/goatBot";
import type { ReactNode } from "react";
import { userEvent } from "vite-plus/test/browser";
import { expect, it, vi } from "vite-plus/test";

import { render } from "../../../test/render";
import { GoatBotQuestionCard } from "./GoatBotQuestionCard";
import { GoatBotTypedAnswersScope } from "./GoatBotTypedAnswers";
import { navigationBlocked, resetNavigationHoldsForTests } from "~/lib/navigationHolds";

const question: Extract<GoatBotRow, { kind: "bot" }> = {
  kind: "bot",
  id: "q",
  text: "Short or detailed?",
  createdAt: "2026-11-11T00:00:00Z",
  tone: "question",
  proactive: false,
  replyTo: null,
  options: ["Short summary", "Detailed summary"],
  choices: ["Short summary", "Detailed summary"],
  answerTaskId: "task-1",
  firstInGroup: true,
  groupPosition: "single",
};

/** The card as a chat holds it: typed answers live in the chat's scope. */
const inChat = (card: ReactNode) => (
  <GoatBotTypedAnswersScope destination="env:bot" visibleTurnItems={[]}>
    {card}
  </GoatBotTypedAnswersScope>
);

it("sends a lettered choice, or what the person types as something else, to the question's task", async () => {
  const onPick = vi.fn<(answer: string, taskId?: string, questionId?: string) => void>();
  await using screen = await render(
    inChat(
      <GoatBotQuestionCard
        row={{ ...question, answerQuestionId: "question-1" }}
        body={question.text}
        onPick={onPick}
      />,
    ),
    { router: false }, // No links inside the card.
  );
  await expect.element(screen.getByRole("button", { name: "A. Short summary" })).toBeVisible();
  await screen.getByRole("button", { name: "B. Detailed summary" }).click();
  // The task's own question goes with its id, so the server records which message answered it.
  expect(onPick).toHaveBeenLastCalledWith("Detailed summary", "task-1", "question-1");
  await userEvent.type(screen.getByRole("textbox", { name: "Something else" }), "Both{Enter}");
  expect(onPick).toHaveBeenLastCalledWith("Both", "task-1", "question-1");
  await expect.element(screen.getByRole("textbox", { name: "Something else" })).toHaveValue("");
});

it("an answer being typed holds back a New bot open until it is sent", async () => {
  resetNavigationHoldsForTests();
  await using screen = await render(
    inChat(<GoatBotQuestionCard row={question} body={question.text} onPick={() => {}} />),
    { router: false }, // No links inside the card.
  );
  const field = screen.getByRole("textbox", { name: "Something else" });
  await userEvent.type(field, "Both");
  expect(navigationBlocked()).toBe(true);
  await userEvent.type(field, "{Enter}");
  await expect.element(field).toHaveValue("");
  expect(navigationBlocked()).toBe(false);
});

it("keeps only the picked row once the question is answered", async () => {
  const answered = { ...question, options: [], answer: "Detailed summary", answerIndex: 1 };
  await using screen = await render(
    inChat(<GoatBotQuestionCard row={answered} body={answered.text} onPick={() => {}} />),
    { router: false }, // No links inside the card.
  );
  await expect.element(screen.getByText("You answered B:")).toBeInTheDocument();
  await expect.element(screen.getByText("Detailed summary")).toBeVisible();
  expect(screen.container.textContent).not.toContain("Short summary");
  expect(screen.container.querySelectorAll("button")).toHaveLength(0);
  expect(screen.container.querySelector("input")).toBeNull();
  await screen.rerender(
    inChat(
      <GoatBotQuestionCard
        row={{ ...answered, answerSending: true }}
        body={answered.text}
        onPick={() => {}}
      />,
    ),
  );
  await expect.element(screen.getByText("Sending…")).toBeVisible();
});

it("exposes the free-form answer in the active language", async () => {
  await using screen = await render(
    <GTProvider locale="zh" translations={{ zh: chinese }}>
      {inChat(<GoatBotQuestionCard row={question} body={question.text} onPick={() => {}} />)}
    </GTProvider>,
    { router: false },
  );
  const other = screen.getByRole("textbox", { name: "其他回答" });
  await expect.element(other).toHaveAttribute("placeholder", "其他回答");
});
