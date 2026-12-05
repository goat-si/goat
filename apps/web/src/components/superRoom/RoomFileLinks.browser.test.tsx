import "~/index.css";
import { page } from "vite-plus/test/browser";
import { expect, it, vi } from "vite-plus/test";
import { EnvironmentId } from "@goat/contracts";
import { render } from "../../../test/render";
import { RoomAnswerComparison } from "./RoomAnswerComparison";

// Isolate the preview callback from filesystem permissions and the file-open preference.
vi.mock("../ChatMarkdown", () => ({
  default: ({
    cwd,
    onPreviewFile,
  }: {
    cwd: string;
    onPreviewFile: (file: string, line: number) => void;
  }) => <button onClick={() => onPreviewFile("result.ts", 3)}>Open in {cwd}</button>,
}));

it("opens the same relative link against the selected answer author's worktree", async () => {
  await page.viewport(1100, 780);
  const onPreviewFile = vi.fn();
  const answers = ["alpha", "bravo"].map((author, i) => ({
    seq: i + 1,
    author,
    worktreePath: "/rooms/" + author,
    text: "[Review artifact](./result.ts:3)",
  }));
  await using screen = await render(
    <RoomAnswerComparison
      answers={answers}
      members={[]}
      cwd="/project"
      name={(s) => s}
      environmentId={EnvironmentId.make("simulated")}
      format={(s) => s}
      disabled={false}
      onReview={vi.fn()}
      onPreviewFile={onPreviewFile}
    />,
  );
  for (const answer of answers) {
    await screen.getByRole("button", { name: "Compare answers" }).click();
    await page.getByRole("button", { name: "Open in " + answer.worktreePath }).click();
    expect(onPreviewFile.mock.lastCall).toEqual([answer.worktreePath, "result.ts", 3]);
  }
});
