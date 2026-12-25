// @vitest-environment jsdom
// The forms' typed text while a desktop window changes clients: it stays with the person who typed it, and with nobody else.
import { act } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { openWindow, renderer, RestartableHost, type AccountAnswer } from "../test/restartableHost.tsx";

vi.setConfig({ testTimeout: 30_000 });

let host: RestartableHost;
const open: Array<{ close(): void }> = [];
beforeEach(() => {
  vi.useFakeTimers();
  localStorage.clear();
  host = new RestartableHost();
});
afterEach(() => {
  for (const window_ of open.splice(0)) window_.close();
  delete window.goat2Host;
  localStorage.clear();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

/** A window with one comment field, and the Git dialogs' texts of one repository. */
async function form() {
  const m = await renderer();
  const { keptPlace, unlessChanged, useKeptText } = await import("./keptText.ts");
  const git = await import("../forge/gitDialogText.ts");
  let keep: (next: string | undefined | ((current: string | undefined) => string | undefined)) => void = () => {};
  function Comment() {
    const [text = "", setText] = useKeptText<string>(keptPlace("issue-comment", "repo", 7));
    keep = setText;
    return <p>{text}</p>;
  }
  const app = openWindow(m, host, <Comment />, "/");
  open.push(app);
  await app.pass();
  return {
    app,
    text: () => app.container.querySelector("p")?.textContent,
    type: (text: string) => act(() => keep(text)),
    /** The end of a send that began now. */
    sending: (sent: string) => { const setter = keep; return () => act(() => setter(unlessChanged(sent))); },
    message: () => git.readGitDialogText(app.client(), "repo").message,
    typeMessage: (message: string) => git.keepGitDialogText(app.client(), "repo", { message }),
  };
}
const restart = (account: AccountAnswer) => { host.stop(); host.account = account; host.start(); };

it("keeps a comment and a commit message for the same owner through a restart", async () => {
  host.start();
  const m = await form();
  m.type("half a comment");
  m.typeMessage("half a message");
  restart("owner");
  await m.app.pass(2_000);
  expect([m.text(), m.message()]).toEqual(["half a comment", "half a message"]);
});

it("adds what was typed before the account was confirmed, after the earlier text", async () => {
  host.start();
  const m = await form();
  m.type("earlier");
  m.typeMessage("earlier message");
  restart("network-error");
  await m.app.pass(40_000);
  expect([m.text(), m.message()]).toEqual(["", ""]);
  m.type("meanwhile");
  m.typeMessage("message meanwhile");
  restart("network-error");
  await m.app.pass(40_000);
  expect([m.text(), m.message()]).toEqual(["meanwhile", "message meanwhile"]);
  host.account = "owner";
  await m.app.pass(20_000);
  expect([m.text(), m.message()]).toEqual(["earlier\n\nmeanwhile", "earlier message\n\nmessage meanwhile"]);
});

it("clears a sent comment when the account was confirmed while it was on its way", async () => {
  host.account = "network-error";
  host.start();
  const m = await form();
  await m.app.pass(40_000);
  m.type("sent comment");
  const sent = m.sending("sent comment");
  host.account = "owner";
  await m.app.pass(20_000);
  expect(m.text()).toBe("sent comment");
  sent();
  expect(m.text()).toBe("");
});

it.each<[string, AccountAnswer]>([["another account", "someone-else"], ["a signed-out host", null], ["a refused device", "refused"]])(
  "shows nothing of it to %s, nor to the owner after it", async (_name, answer) => {
    host.start();
    const m = await form();
    m.type("earlier");
    m.typeMessage("earlier message");
    restart("network-error");
    await m.app.pass(40_000);
    m.type("meanwhile");
    m.typeMessage("message meanwhile");
    host.account = answer;
    await m.app.pass(40_000);
    expect([m.text() ?? "", m.message()]).toEqual(["", ""]);
    restart("owner");
    await m.app.pass(40_000);
    expect([m.text(), m.message()]).toEqual(["", ""]);
  });

it("keeps the text of someone who uses the app without signing in, and gives it to no account", async () => {
  localStorage.setItem("goat2.authGate.skippedLocal", "1");
  host.account = null;
  host.start();
  const m = await form();
  m.type("half a comment");
  m.typeMessage("half a message");
  restart(null);
  await m.app.pass(40_000);
  expect([m.text(), m.message()]).toEqual(["half a comment", "half a message"]);
  restart("owner");
  await m.app.pass(40_000);
  expect([m.text(), m.message()]).toEqual(["", ""]);
});
