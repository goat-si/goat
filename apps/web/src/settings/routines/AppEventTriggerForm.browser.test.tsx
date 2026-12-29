import "../../app.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import type { HostClient } from "../../host/client.ts";
import "../../i18n/groups/settings.ts";
import { RoutineCreatePanel } from "./RoutineCreatePanel.tsx";
import { getRoutinesCopy } from "./copy.ts";

it("shows that the chosen connection is gone, and creates nothing for it until it is back or another one is chosen", async () => {
  const mail = { provider: "email", connectionId: "email-1", label: "Work mail", eventTypes: ["email.received"], transport: "push", available: true };
  const slack = (connectionId: string, label: string) => ({ provider: "slack", connectionId, label, eventTypes: ["message"], transport: "push", available: true });
  let catalog = [mail, slack("slack-1", "Team"), slack("slack-2", "Customers")];
  const hostClient = { getSnapshot: () => ({ connection: "open" }), command: vi.fn(async () => ({ ok: true, value: { appEventCatalog: catalog } })) } as unknown as HostClient;
  const onSubmit = vi.fn(async (_input: { readonly schedule: unknown }) => ({ ok: true as const }));
  const mount = document.createElement("div");
  mount.style.cssText = "position:fixed;inset:0;overflow:auto;background:var(--surface-well);z-index:1000";
  document.body.append(mount);
  const root = createRoot(mount);
  try {
    await act(async () => root.render(<RoutineCreatePanel locale="en" copy={getRoutinesCopy("en")} hostClient={hostClient} onSubmit={onSubmit} onCancel={() => {}} />));
    await act(async () => {});
    const text = mount.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>('input[name="routineTitle"], textarea[name="routinePrompt"]');
    for (const field of text) await page.elementLocator(field).fill("Answer");
    const appEvent = page.getByRole("radio", { name: "App event" });
    const connection = page.getByLabelText("Connection");
    await appEvent.click();
    await page.getByLabelText("Provider").selectOptions("slack");
    await connection.selectOptions("slack-2");
    catalog = [mail, slack("slack-1", "Team")];
    await page.getByRole("radio", { name: "Interval" }).click();
    await appEvent.click();
    await expect.element(connection).toHaveDisplayValue(/Customers.*Unavailable/);
    const submit = page.elementLocator(mount.querySelector('button[type="submit"]')!);
    await submit.click();
    expect(onSubmit).not.toHaveBeenCalled();
    await connection.selectOptions("slack-1");
    await submit.click();
    await expect.poll(() => onSubmit.mock.calls[0]?.[0].schedule).toMatchObject({ connectionId: "slack-1" });
  } finally {
    await act(async () => root.unmount());
    mount.remove();
  }
});
