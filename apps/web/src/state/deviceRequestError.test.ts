import * as Cause from "effect/Cause";
import { describe, expect, it } from "vitest";
import {
  DeviceRequestError,
  parsePhysicalIosRecovery,
  physicalIosRecoveryFromDetails,
  physicalIosRecoveryOf,
  readDeviceRequestError,
} from "./deviceRequestError.ts";

describe("readDeviceRequestError", () => {
  it("keeps the public message and code and the allowlisted usbmuxd recovery of a 503", async () => {
    const error = await readDeviceRequestError(
      Response.json({ ok: false, code: "sidecar_unavailable", message: "Device service unavailable", recovery: "usbmuxd_unreachable", hint: "usbmuxd is not reachable" }, { status: 503 }),
    );
    expect(error).toBeInstanceOf(DeviceRequestError);
    expect([error.message, error.status, error.code, error.recovery]).toEqual(["Device service unavailable", 503, "sidecar_unavailable", "usbmuxd_unreachable"]);
  });

  it("drops a recovery id it does not know, and reads older and plain-text bodies as before", async () => {
    const unknown = await readDeviceRequestError(Response.json({ code: "sidecar_unavailable", message: "Device service unavailable", recovery: "run_this_command" }, { status: 503 }));
    expect(unknown.recovery).toBeNull();
    const legacy = await readDeviceRequestError(Response.json({ ok: false, code: "sidecar_unavailable", message: "Device service unavailable" }, { status: 503 }));
    expect([legacy.message, legacy.recovery]).toEqual(["Device service unavailable", null]);
    const preferError = await readDeviceRequestError(Response.json({ error: "Not a physical Android phone", message: "ignored" }, { status: 400 }));
    expect(preferError.message).toBe("Not a physical Android phone");
    const plain = await readDeviceRequestError(new Response("sidecar busy", { status: 503 }));
    expect([plain.message, plain.code, plain.recovery]).toEqual(["sidecar busy", null, null]);
    const empty = await readDeviceRequestError(new Response("", { status: 502, statusText: "Bad Gateway" }));
    expect(empty.message).toBe("502 Bad Gateway");
  });

  it("finds the recovery id inside a failed command's Cause only for a typed device error", () => {
    const typed = new DeviceRequestError("Device service unavailable", 503, "sidecar_unavailable", "usbmuxd_unreachable");
    expect(physicalIosRecoveryOf(Cause.fail(typed))).toBe("usbmuxd_unreachable");
    expect(physicalIosRecoveryOf(Cause.fail(new Error("No live GOAT host is connected for devices.")))).toBeNull();
    expect(parsePhysicalIosRecovery("usbmuxd_unreachable")).toBe("usbmuxd_unreachable");
    expect(parsePhysicalIosRecovery(undefined)).toBeNull();
  });

  it("reads another machine's recovery id from CommandError.details, allowlisted", () => {
    expect(physicalIosRecoveryFromDetails({ recovery: "usbmuxd_unreachable" })).toBe("usbmuxd_unreachable");
    expect(physicalIosRecoveryFromDetails({ recovery: "rm -rf" })).toBeNull();
    expect(physicalIosRecoveryFromDetails(undefined)).toBeNull();
    expect(physicalIosRecoveryFromDetails(["usbmuxd_unreachable"])).toBeNull();
  });
});
