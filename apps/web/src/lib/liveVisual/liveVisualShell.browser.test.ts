// The live visual shell in a real Chromium. Chromium does not know the CSP directive webrtc 'block' (it logs it as
// unrecognized), so there the shell's script lockdown takes the RTC constructors away. This runs a final visual inside
// the served shell and asks its own window what it can reach. It checks that window only.
import { afterEach, describe, expect, it } from "vitest";
import { GOAT_VIZ_PATCH_TYPE } from "@goat2/client/html-render";

const frames: HTMLIFrameElement[] = [];
afterEach(() => {
  for (const frame of frames.splice(0)) frame.remove();
});

const PROBE =
  "<p>visual</p><script>(function(){var made='refused';try{new RTCPeerConnection();made='connected';}catch(_e){}" +
  "parent.postMessage({marker:'rtc-probe',data:{rtc:typeof window.RTCPeerConnection," +
  "webkit:typeof window.webkitRTCPeerConnection,made:made}},'*');})();</script>";

describe("live visual shell in Chromium", () => {
  it("leaves no RTC constructor in the visual's own window", async () => {
    const frame = document.createElement("iframe");
    frame.setAttribute("sandbox", "allow-scripts allow-forms");
    frame.src = "/live-visual-shell.html";
    frames.push(frame);
    const probe = new Promise<unknown>((resolve) => {
      const on = (event: MessageEvent) => {
        if (event.source !== frame.contentWindow || event.data?.marker !== "rtc-probe") return;
        window.removeEventListener("message", on);
        resolve(event.data.data);
      };
      window.addEventListener("message", on);
    });
    frame.addEventListener("load", () => {
      frame.contentWindow?.postMessage({ type: GOAT_VIZ_PATCH_TYPE, seq: 1, html: PROBE, isFinal: true }, "*");
    });
    document.body.append(frame);
    expect(await probe).toEqual({ rtc: "undefined", webkit: "undefined", made: "refused" });
  });
});
