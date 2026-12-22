import type { ProviderAuthResponse } from "@goat2/contracts";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import ProviderAuthTerminal from "./settings/ProviderAuthTerminal";
import { V1Boundary } from "../V1Boundary";

type TerminalResponse = Extract<ProviderAuthResponse, { type: "terminal" }>;

it("loads the Ghostty assets and replies to the provider from the sign-in terminal", async ({ onTestFinished }) => {
  const host = document.createElement("div");
  host.style.width = "320px";
  document.body.append(host);
  const root = createRoot(host);
  onTestFinished(() => {
    root.unmount();
    host.remove();
  });
  const reply = Promise.withResolvers<TerminalResponse>();
  const resize = Promise.withResolvers<NonNullable<TerminalResponse["size"]>>();

  root.render(
    <V1Boundary>
      <ProviderAuthTerminal
        output={"Sign in\r\n\x1b[5n"}
        onResponse={(response) => {
          if (response.size) resize.resolve(response.size);
          else if (response.data) reply.resolve(response);
        }}
      />
    </V1Boundary>,
  );
  // A status report travels from the loaded core through the WASM PTY trampoline.
  expect(await reply.promise).toEqual({ type: "terminal", data: "\x1b[0n" });
  const { cols, rows } = await resize.promise;
  expect(cols).toBeGreaterThan(1);
  expect(rows).toBeGreaterThan(1);
  expect(host.querySelector("canvas")?.width).toBeGreaterThan(1);
  expect(host.querySelector('textarea[aria-label="Terminal input"]')).not.toBeNull();
  const fonts = Array.from(document.fonts, (face) => ({ family: face.family, status: face.status }));
  expect(fonts).toContainEqual({ family: '"Symbols Nerd Font Mono"', status: "loaded" });
});

it("keeps the sign-in terminal and its question open until a hazardous paste is answered", async ({ onTestFinished }) => {
  const host = document.createElement("div");
  host.style.width = "320px";
  document.body.append(host);
  const root = createRoot(host);
  onTestFinished(() => {
    root.unmount();
    host.remove();
  });
  const sent: string[] = [];
  root.render(
    <V1Boundary>
      <ProviderAuthTerminal output="Code: " onResponse={(response) => void sent.push(response.data)} />
    </V1Boundary>,
  );
  const input = () => host.querySelector<HTMLTextAreaElement>('textarea[aria-label="Terminal input"]');
  await expect.poll(input).not.toBeNull();
  await expect.poll(() => host.querySelector("canvas")?.width ?? 0).toBeGreaterThan(1);
  const opened = input();
  const clipboardData = new DataTransfer();
  clipboardData.setData("text/plain", "first\nsecond");
  // The surface listens once its core has loaded, which the first reported size shows.
  await expect.poll(() => sent.length).toBeGreaterThan(0);
  opened!.dispatchEvent(new ClipboardEvent("paste", { clipboardData, cancelable: true, bubbles: true }));
  const confirm = () =>
    [...document.querySelectorAll<HTMLButtonElement>("[data-terminal-paste-confirm] button")].find(
      (button) => button.textContent === "Paste anyway",
    );
  await expect.poll(confirm).toBeTruthy();
  // A rebuilt terminal would have replaced its input in the render that opened the question.
  expect(input()).toBe(opened);
  expect(sent.join("")).toBe("");
  confirm()!.click();
  await expect.poll(() => sent.join("")).toMatch(/^first[\r\n]second$/);
});
