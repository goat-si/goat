// @vitest-environment jsdom
import { expect, it } from "vitest";
import { serializeRenderedMarkdownFragment, serializeTableElementToHtml } from "./markdown-clipboard";

it("serializes quote children and table breaks", () => {
  const root = document.createElement("div");
  expect(serializeRenderedMarkdownFragment(root)).toBe("");
  root.innerHTML = "<blockquote><p>😀 <strong>bold</strong></p><p>next</p></blockquote>";
  expect(serializeRenderedMarkdownFragment(root)).toBe("> 😀 **bold**\n>\n> next");
  root.textContent = "😀\ud800".repeat(10000);
  expect(serializeRenderedMarkdownFragment(root)).toBe("😀\ud800".repeat(10000));
  root.innerHTML = "<table><tbody><tr><td> alpha <br> beta </td></tr></tbody></table>";
  const table = root.querySelector("table");
  if (!table) throw new Error("table missing");
  expect(serializeTableElementToHtml(table)).toContain("alpha<br>beta");
});
