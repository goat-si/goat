// Security & cancellation guards for BrowserJavaScriptDialogs: sync prompt fail-closed & URL/origin sanitization.
import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { describe, it } from "node:test";
import { createBrowserJavaScriptDialogs } from "./BrowserJavaScriptDialogs.ts";
import * as GuestProtocol from "./GuestProtocol.ts";

interface FakeSyncEvent {
  senderFrame?: { origin?: string; url?: string } | null;
  returnValue: unknown;
}

function makeFakeGuest(id: number, url = "https://app.example/page") {
  let destroyed = false;
  const ipc = new EventEmitter();
  const guest = Object.assign(new EventEmitter(), {
    id, ipc, isDestroyed: () => destroyed, getURL: () => url,
  });
  return { guest: guest as unknown as Electron.WebContents, ipc, emit: guest.emit.bind(guest) };
}

describe("BrowserJavaScriptDialogs security & fail-closed cancellation", () => {
  it("B1a: derives sync prompt origin from senderFrame, caps lengths, and fails closed to null on cancel/navigation/dispose", () => {
    const channel = GuestProtocol.PREVIEW_SYNC_PROMPT_CHANNEL;
    const { guest, ipc, emit } = makeFakeGuest(101, "https://top.example/app");
    const dialogs = createBrowserJavaScriptDialogs({ now: () => 1_700_000_000_000 });
    const dispose = dialogs.install(guest, { tabId: "tab-1", isAgentOrBackground: () => true });

    const ev: FakeSyncEvent = { senderFrame: { origin: "https://frame.example" }, returnValue: Symbol("unset") };
    ipc.emit(channel, ev, { message: "M".repeat(70_000), defaultPromptText: "D".repeat(70_000), origin: "https://spoofed.evil" });
    const open = dialogs.getState(101).open;
    assert.equal(open?.origin, "https://frame.example");
    assert.equal(open?.message.length, 65_536);
    assert.equal(open?.defaultPromptText.length, 65_536);
    emit("-cancel-dialogs");
    assert.equal(ev.returnValue, null);

    const evNav: FakeSyncEvent = { returnValue: Symbol("unset") };
    ipc.emit(channel, evNav, { message: "Step 2", defaultPromptText: "" });
    emit("did-start-navigation", { isMainFrame: true, isSameDocument: true });
    assert.equal(dialogs.hasOpen(101), true);
    emit("did-start-navigation", { isMainFrame: true, isSameDocument: false });
    assert.equal(evNav.returnValue, null);

    const evDispose: FakeSyncEvent = { returnValue: Symbol("unset") };
    ipc.emit(channel, evDispose, { message: "Step 3", defaultPromptText: "" });
    dispose({ closing: true });
    assert.equal(evDispose.returnValue, null);
    assert.equal(ipc.listenerCount(channel), 0);
  });

  it("G2-BRW-3: strips query/fragment/credentials, omits unparseable/non-HTTP(S) origins, and never borrows top-frame url for subframes", () => {
    const channel = GuestProtocol.PREVIEW_SYNC_PROMPT_CHANNEL;
    const { guest, ipc, emit } = makeFakeGuest(301, "https://top.example/dashboard?top_secret=999#frag");
    const dialogs = createBrowserJavaScriptDialogs({ now: () => 1_700_000_000_000 });
    const dispose = dialogs.install(guest, { tabId: "tab-origin", isAgentOrBackground: () => true });

    emit("-run-dialog", {
      dialogType: "confirm",
      messageText: "Submit?",
      defaultPromptText: "",
      frame: { origin: "https://Sub.Frame.EXAMPLE:443", url: "https://user:pass@Sub.Frame.EXAMPLE:443/checkout/pay?token=secret-123#sec" },
    }, () => undefined);
    assert.deepEqual(dialogs.observedDialog(301), {
      seq: 1, type: "confirm", message: "Submit?", origin: "https://sub.frame.example", url: "https://sub.frame.example/checkout/pay",
    });
    dialogs.answer(301, { accept: false });

    for (const badFrame of [
      { url: "not a url ?token=leak", origin: "raw-unparsed-origin" },
      { url: "data:text/html,<script>alert('secret')</script>", origin: "null" },
      { url: "javascript:alert('secret')", origin: "" },
      { url: "file:///Users/alice/secret.html", origin: "file://" },
    ]) {
      emit("-run-dialog", { dialogType: "confirm", messageText: "Check", defaultPromptText: "", frame: badFrame }, () => undefined);
      const observed = dialogs.observedDialog(301);
      assert.equal("origin" in observed!, false);
      assert.equal("url" in observed!, false);
      dialogs.answer(301, { accept: false });
    }

    const evSub: FakeSyncEvent = { senderFrame: { origin: "https://other.example" }, returnValue: Symbol("unset") };
    ipc.emit(channel, evSub, { message: "Other?", defaultPromptText: "" });
    assert.deepEqual(dialogs.observedDialog(301), { seq: 6, type: "prompt", message: "Other?", origin: "https://other.example" });
    dialogs.answer(301, { accept: false });
    dispose();
  });
});
