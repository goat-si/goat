import { expect, it } from "vitest";
import { terminalText } from "./SignInTerminal";

it("cleans terminal controls while preserving UTF-16 text", () => {
  expect(terminalText("")).toBe("");
  expect(terminalText("😀\ud800\r\n\u001b[31mred\u001b[0m\u007f")).toBe("😀\ud800\nred");
  expect(terminalText("x\r".repeat(10000))).toBe("x\n".repeat(10000));
});
