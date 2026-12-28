// The servers card against the demo host: what it shows, and exactly which commands a person's clicks send.
import "../app.css";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { ConfirmDialogHost } from "../ConfirmDialogHost.tsx";
import { HostClient } from "../host/client.ts";
import { demoWorld, withProjectScripts } from "../host/demoWorld.ts";
import { FakeProjectServers, fakeProjectServer } from "../host/fake-host/projectServersScene.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { setHostedHttpSource } from "../hosted/hostedHttp.ts";
import { memoryStorage } from "../host/outbox.ts";
import { readProjectServers } from "./projectServersStore.ts";
import { ProjectServersCard } from "./ProjectServersCard.tsx";

const cleanups: Array<() => void> = [];
const opened = vi.fn();
beforeEach(async () => { await page.viewport(900, 900); vi.spyOn(window, "open").mockImplementation((url) => { opened(url); return window; }); });
afterEach(() => { for (const cleanup of cleanups.splice(0).reverse()) cleanup(); opened.mockReset(); vi.restoreAllMocks(); });

async function show(scene: FakeProjectServers | null = new FakeProjectServers()) {
  const fake = new FakeHost(withProjectScripts(demoWorld()));
  if (scene) fake.serveProjectServers(scene);
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const element = document.body.appendChild(document.createElement("div"));
  const root = createRoot(element);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ProjectServersCard projectId="api-server" /><ConfirmDialogHost /></HostProvider>);
  cleanups.push(() => { root.unmount(); client.close(); element.remove(); });
  return { fake, client, element, scene: scene ?? new FakeProjectServers([]) };
}
const row = (name: string) => page.getByRole("listitem").filter({ hasText: name });
const button = (name: string) => page.getByRole("button", { name, exact: true });
const sent = (scene: FakeProjectServers) => scene.seen.filter((frame) => frame.type !== "project_server_list" && frame.type !== "project_server_logs")
  .map((frame) => [frame.type.replace("project_server_", ""), "serverId" in frame ? frame.serverId : null, "action" in frame ? frame.action : "keepRunning" in frame ? frame.keepRunning : null]);

it("shows nothing on a host without project servers, and appears when the host says it has them", async () => {
  const { fake, client, element } = await show(null);
  const heard = vi.fn();
  cleanups.push(client.watchHostStatus(heard));
  await vi.waitFor(() => expect(heard).toHaveBeenCalled());
  expect(element.querySelector("[data-project-servers]")).toBeNull();
  expect(fake.received.filter((frame) => frame.type.startsWith("project_server_"))).toEqual([]);
  fake.serveProjectServers(new FakeProjectServers([]));
  await expect.element(page.getByText("No servers yet.", { exact: false })).toBeVisible();
});

it("says of each server what it is, where it listens and why it ended", async () => {
  await show();
  await expect.element(row("web")).toMatchTextContent("Running127.0.0.1:19001 · pnpm --filter web dev -- --port 19001Kept running·Used 4m ago·312 MB");
  await expect.element(row("docs")).toMatchTextContent("Starting");
  await expect.element(row("storybook")).toMatchTextContent("Crashed127.0.0.1:19004 · pnpm storybookExited with code 1");
  await expect.element(row("preview")).toMatchTextContent("Stopped because nobody used it");
  // Nothing listens yet while it starts. An ended server offers the restart in the place of Open.
  await expect.element(button("Open docs")).toHaveAttribute("aria-disabled", "true");
  await expect.element(button("Restart storybook")).toBeVisible();
});

it("opens the address the host answers with", async () => {
  const { scene } = await show();
  await expect.element(button("Open api")).toBeVisible();
  // The server moved to another port since the list was read.
  scene.servers = scene.servers.map((server) => (server.name === "api" ? { ...server, url: "http://127.0.0.1:19022/" } : server));
  await userEvent.click(button("Open api"));
  await vi.waitFor(() => expect(opened).toHaveBeenCalledWith("http://127.0.0.1:19022/"));
  expect(sent(scene)).toEqual([["action", "srv-api", "open"]]);
});

it("restarts, stops and removes one server, and asks before it removes", async () => {
  const { scene } = await show();
  await userEvent.click(button("Restart storybook"));
  await expect.element(row("storybook")).toMatchTextContent("Running");
  await userEvent.click(button("More actions for api"));
  await userEvent.click(page.getByRole("menuitem", { name: "Stop" }));
  await expect.element(row("api")).toMatchTextContent("Stopped");
  for (const answer of ["Cancel", "Confirm"]) {
    await userEvent.click(button("More actions for preview"));
    await userEvent.click(page.getByRole("menuitem", { name: "Remove" }));
    await userEvent.click(page.getByRole("alertdialog").getByRole("button", { name: answer }));
    if (answer === "Cancel") expect(sent(scene)).toHaveLength(2);
  }
  await vi.waitFor(() => expect(row("preview").elements()).toHaveLength(0));
  expect(sent(scene)).toEqual([["action", "srv-storybook", "restart"], ["action", "srv-api", "stop"], ["action", "srv-preview", "remove"]]);
});

it("keeps a server running only when the person says so, and says what that means", async () => {
  const { scene } = await show();
  await userEvent.click(button("More actions for api"));
  const keep = page.getByRole("menuitemcheckbox");
  await expect.element(keep).toMatchTextContent("after you quit GOAT");
  await expect.element(keep).toHaveAttribute("aria-checked", "false");
  expect(sent(scene)).toEqual([]);
  await userEvent.click(keep);
  await expect.element(row("api")).toMatchTextContent("Kept running");
  expect(sent(scene)).toEqual([["set_keep_running", "srv-api", true]]);
});

it("stops all, and asks first only when that ends a server the person keeps running", async () => {
  const { scene } = await show();
  await userEvent.click(button("Stop all"));
  await userEvent.click(page.getByRole("alertdialog").getByRole("button", { name: "Cancel" }));
  expect(sent(scene)).toEqual([]);
  scene.servers = scene.servers.map((server) => ({ ...server, keepRunning: false }));
  await userEvent.click(button("More actions for web"));
  await userEvent.click(page.getByRole("menuitemcheckbox"));
  await expect.element(row("web")).not.toMatchTextContent("Kept running");
  await userEvent.click(button("Stop all"));
  // One left to stop is no longer "all".
  await expect.element(button("Stop all")).not.toBeInTheDocument();
  expect(sent(scene).at(-1)).toEqual(["stop_all", null, null]);
  expect(scene.seen.at(-1)).toMatchObject({ projectId: "api-server" });
});

it("shows the state after a refused command and lets the person try again", async () => {
  const { scene } = await show(new FakeProjectServers([fakeProjectServer("srv-web", { name: "web" })]));
  scene.refusals.stop = { reason: "unavailable", message: "The server did not end." };
  for (const status of ["Running", "Stopped"]) {
    await userEvent.click(button("More actions for web"));
    await userEvent.click(page.getByRole("menuitem", { name: "Stop" }));
    await expect.element(row("web")).toMatchTextContent(status);
  }
  expect(sent(scene)).toHaveLength(2);
});

it("offers a retry when the list cannot be read", async () => {
  const scene = new FakeProjectServers([fakeProjectServer("srv-web", { name: "web" })]);
  scene.refusals.project_server_list = { reason: "unavailable", message: "The list could not be read." };
  await show(scene);
  await expect.element(page.getByRole("alert")).toMatchTextContent("The list could not be read.");
  await userEvent.click(button("Try again"));
  await expect.element(row("web")).toBeVisible();
  await expect.element(page.getByRole("alert")).not.toBeInTheDocument();
});

it("lets the hosted web do all but open a loopback address, and shows nothing where the host refuses it", async () => {
  setHostedHttpSource(() => null);
  cleanups.push(() => setHostedHttpSource(null));
  const { scene } = await show();
  await expect.element(button("Open api")).toHaveAttribute("aria-description", "This address only works on the computer the server runs on.");
  await userEvent.click(button("Open api"), { force: true });
  await userEvent.click(button("Restart storybook"));
  await expect.element(row("storybook")).toMatchTextContent("Running");
  expect(sent(scene)).toEqual([["action", "srv-storybook", "restart"]]);
  expect(opened).not.toHaveBeenCalled();
  for (const cleanup of cleanups.splice(1).reverse()) cleanup();
  const refused = new FakeProjectServers();
  refused.refusals.project_server_list = { reason: "scope", message: "Not allowed.", code: "permission_denied" };
  const { client, element } = await show(refused);
  await vi.waitFor(() => expect(readProjectServers(client, "api-server").isDenied).toBe(true));
  expect(element.querySelector("[data-project-servers]")).toBeNull();
});

it("follows the output, and stands still while the person reads further up", async () => {
  const { scene } = await show();
  await userEvent.click(button("Logs of api"));
  const output = page.getByRole("log");
  await expect.element(output).toMatchTextContent("Listening on http://127.0.0.1:19002/");
  const pane = output.element() as HTMLElement;
  const fromEnd = () => Math.round(pane.scrollHeight - pane.scrollTop - pane.clientHeight);
  await vi.waitFor(() => expect(fromEnd()).toBeLessThan(2));
  scene.write("srv-api", "second\n");
  await expect.element(output, { timeout: 5_000 }).toMatchTextContent("second");
  expect(fromEnd()).toBeLessThan(2);
  pane.scrollTop = 40;
  await expect.element(button("Jump to latest")).toBeVisible();
  scene.write("srv-api", "third\n");
  await userEvent.click(button("Refresh"));
  await expect.element(output).toMatchTextContent("third");
  expect(pane.scrollTop).toBe(40);
  await userEvent.click(button("Jump to latest"));
  await vi.waitFor(() => expect(fromEnd()).toBeLessThan(2));
  await expect.element(button("Jump to latest")).not.toBeInTheDocument();
});

it("copies the output without its colour codes", async () => {
  await show();
  const written = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue();
  await userEvent.click(button("Logs of api"));
  await userEvent.click(button("Copy"));
  await expect.element(button("Copied")).toBeVisible();
  expect(written.mock.calls[0]?.[0]).toContain("10:00 GET /assets/0.js 200\n");
});
