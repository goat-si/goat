import "../../app.css";
import "../../index.css";
import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
import { V1I18n } from "../../i18n";
import { getSecretsCopy } from "./copy";
import { SecretCreatePanel } from "./SecretCreatePanel";
import { SecretRowCard } from "./SecretRowCard";
import type { SecretEntry } from "./types";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const cleanup: Array<() => void> = [];

afterEach(async () => {
  for (const fn of cleanup.splice(0)) await act(async () => fn());
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-theme");
  document.body.innerHTML = "";
});

const SAMPLE_ENTRY: SecretEntry = {
  id: "sec-1",
  name: "OPENAI_API_KEY",
  scope: "global",
  domain: "api.openai.com",
  description: "API credential for model routing",
  source: "local_vault",
  createdAt: "2026-12-01T00:00:00.000Z",
  rotatedAt: null,
};

for (const theme of ["light", "dark"] as const) {
  it(`closes inline secret panels on Escape while scrubbing password buffer (${theme})`, async () => {
    await page.viewport(820, 680);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.dataset.theme = theme;
    const copy = getSecretsCopy("en");

    function Harness() {
      const [creating, setCreating] = useState(true);
      return (
        <V1I18n>
          <div style={{ minHeight: "100vh", padding: 24, background: "var(--goat2-surface, var(--background))", display: "flex", flexDirection: "column", gap: 16 }}>
            {creating ? (
              <SecretCreatePanel
                copy={copy}
                onSubmit={async () => ({ ok: true, entry: SAMPLE_ENTRY })}
                onCancel={() => setCreating(false)}
              />
            ) : null}
            <SecretRowCard
              entry={SAMPLE_ENTRY}
              locale="en"
              copy={copy}
              onRotate={async () => ({ ok: true, entry: SAMPLE_ENTRY })}
              onRevoke={async () => ({ ok: true })}
            />
          </div>
        </V1I18n>
      );
    }

    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    cleanup.push(() => {
      root.unmount();
      host.remove();
    });

    await act(async () => {
      root.render(<Harness />);
    });

    const secretInput = host.querySelector<HTMLInputElement>("[data-secret-input]")!;
    await userEvent.fill(secretInput, "sk-temporary-buffer");

    await userEvent.keyboard("{Escape}");
    await expect.poll(() => host.querySelector("[data-secret-input]")).toBeNull();
  });
}
