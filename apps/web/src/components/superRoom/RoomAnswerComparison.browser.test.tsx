import "~/index.css";
import { GTProvider } from "gt-react";
import chinese from "../../i18n/translations/zh.json";
import { EnvironmentId } from "@goat/contracts";
import { expect, it, vi } from "vite-plus/test";
import { page } from "vite-plus/test/browser";
import { render } from "../../../test/render";
import { RoomAnswerComparison } from "./RoomAnswerComparison";

it("compares two distinct answers and sends their exact references to the selected reviewer", async () => {
  await page.viewport(1100, 780);
  const members = ["Codex", "OpenCode", "MiniMax", "DSH"].map((handle) => ({ handle }));
  const answers = members.map(({ handle }, i) => ({
    seq: i + 10,
    author: handle,
    text: "**" + handle + "**",
  }));
  const onReview = vi.fn();
  await using screen = await render(
    <RoomAnswerComparison
      answers={answers}
      members={members}
      defaultHandle="Codex"
      environmentId={EnvironmentId.make("simulated")}
      name={(s) => s}
      format={(s) => s}
      disabled={false}
      onReview={onReview}
    />,
  );
  await screen.getByRole("button", { name: "Compare answers" }).click();
  const first = page.getByRole("combobox", { name: "First answer" });
  const second = page.getByRole("combobox", { name: "Second answer" });
  await first.selectOptions("11");
  expect((second.element() as HTMLSelectElement).value).toBe("10");
  await second.selectOptions("13");
  expect(page.getByRole("dialog").element().querySelectorAll("article strong")).toHaveLength(2);
  await page.getByRole("combobox", { name: "Reviewer" }).selectOptions("MiniMax");
  expect(onReview).not.toHaveBeenCalled();
  await page.getByRole("button", { name: "Summarize differences" }).click();
  expect(onReview).toHaveBeenCalledExactlyOnceWith(
    [11, 13],
    "MiniMax",
    "Summarize the differences between these two answers.",
  );
});

it("switches between two Chinese answers in a narrow dark window", async () => {
  await page.viewport(390, 760);
  const root = document.documentElement;
  const wasDark = root.classList.contains("dark");
  root.classList.add("dark");
  try {
    const members = ["Codex", "OpenCode"].map((handle) => ({ handle }));
    await using screen = await render(
      <GTProvider locale="zh" translations={{ zh: chinese }}>
        <RoomAnswerComparison
          answers={members.map(({ handle }, i) => ({
            seq: i + 1,
            author: handle,
            text: "**意见**\n\n" + handle,
          }))}
          members={members}
          defaultHandle="Codex"
          environmentId={EnvironmentId.make("simulated")}
          name={(s) => s}
          format={(s) => s}
          disabled={false}
          onReview={vi.fn()}
        />
      </GTProvider>,
    );
    await screen.getByRole("button", { name: "对比回答" }).click();
    await expect.element(page.getByRole("combobox", { name: "第一份回答" })).toBeVisible();
    await page.getByRole("button", { name: "OpenCode", exact: true }).click();
    await expect.element(page.getByRole("combobox", { name: "第二份回答" })).toBeVisible();
    await expect.element(page.getByRole("button", { name: "总结分歧" })).toBeVisible();
  } finally {
    root.classList.toggle("dark", wasDark);
    await page.viewport(1100, 780);
  }
});
