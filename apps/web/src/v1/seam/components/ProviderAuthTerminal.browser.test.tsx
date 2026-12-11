import type { ProviderAuthResponse } from "@goat2/contracts";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import ProviderAuthTerminal from "../../components/settings/ProviderAuthTerminal";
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
