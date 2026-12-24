import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  chromiumSandboxFixCommand,
  chromiumSandboxLogLine,
  chromiumSandboxStatus,
  isNosuidMount,
  PRESERVED_EXTRA_CA_CERTS_ENV,
  resolvePreservedLinuxExtraCaCerts,
  type ChromiumSandboxFacts,
} from "./linuxSandboxProbe.ts";

const HELPER = "/opt/goat2/chrome-sandbox";
const facts = (over: Partial<ChromiumSandboxFacts> = {}): ChromiumSandboxFacts => ({
  noSandboxSwitch: true,
  helperPath: HELPER,
  helper: "not_set_up",
  helperReadyIn: null,
  appVersion: "2.0.1",
  ...over,
});

describe("Chromium sandbox status on Linux", () => {
  it("reports a running app without a sandbox and the command that sets the helper up", () => {
    const status = chromiumSandboxStatus(facts());
    assert.deepEqual(status, {
      sandboxed: false,
      helper: "not_set_up",
      lostInUpdate: false,
      fixCommand: "sudo chown root:root '/opt/goat2/chrome-sandbox' && sudo chmod 4755 '/opt/goat2/chrome-sandbox'",
    });
    const line = chromiumSandboxLogLine(status);
    assert.match(line, /running without the Chromium sandbox/u);
    assert.doesNotMatch(line, /refus/iu);
  });

  it("says an update took the helper only when another version last saw it set up", () => {
    const lost = chromiumSandboxStatus(facts({ helperReadyIn: "2.0.0" }));
    assert.equal(lost.lostInUpdate, true);
    assert.match(chromiumSandboxLogLine(lost), /update replaced/u);
    assert.equal(chromiumSandboxStatus(facts({ helperReadyIn: "2.0.1" })).lostInUpdate, false);
    for (const helper of ["ready", "blocked", "missing"] as const) {
      assert.equal(chromiumSandboxStatus(facts({ helperReadyIn: "2.0.0", helper })).lostInUpdate, false, helper);
    }
  });

  it("offers no command when it would not help", () => {
    for (const helper of ["ready", "blocked", "missing"] as const) {
      assert.equal(chromiumSandboxStatus(facts({ helper })).fixCommand, null, helper);
    }
  });

  it("finds nosuid on the mount that holds the app", () => {
    const mountinfo = [
      "22 1 254:0 / / rw,relatime - ext4 /dev/vda rw",
      "30 22 0:30 / /home rw,nosuid,nodev - ext4 /dev/vdb rw",
      "31 30 0:31 / /home/a\\040b/apps rw,relatime - ext4 /dev/vdc rw",
      "32 22 0:32 / /mnt rw,nosuid - tmpfs tmpfs rw",
      "33 22 0:33 / /mnt rw,relatime - ext4 /dev/vdd rw",
      "",
    ].join("\n");
    assert.equal(isNosuidMount(mountinfo, "/opt/goat2/chrome-sandbox"), false);
    assert.equal(isNosuidMount(mountinfo, "/home/me/goat2/chrome-sandbox"), true);
    assert.equal(isNosuidMount(mountinfo, "/homestead/chrome-sandbox"), false);
    assert.equal(isNosuidMount(mountinfo, "/home/a b/apps/chrome-sandbox"), false);
    assert.equal(isNosuidMount(mountinfo, "/mnt/chrome-sandbox"), false);
    assert.equal(isNosuidMount("", "/opt/chrome-sandbox"), false);
  });

  it("trusts Chromium's own switch: user namespaces keep the sandbox on without the helper", () => {
    const status = chromiumSandboxStatus(facts({ noSandboxSwitch: false, helperReadyIn: "2.0.0" }));
    assert.equal(status.sandboxed, true);
    assert.equal(status.fixCommand, null);
    assert.match(chromiumSandboxLogLine(status), /sandbox is on/u);
  });

  it("quotes the helper path for a shell", () => {
    assert.equal(
      chromiumSandboxFixCommand("/home/a b/it's $HOME/chrome-sandbox"),
      "sudo chown root:root '/home/a b/it'\\''s $HOME/chrome-sandbox' && sudo chmod 4755 '/home/a b/it'\\''s $HOME/chrome-sandbox'",
    );
  });
});

describe("saved NODE_EXTRA_CA_CERTS", () => {
  it("reads only an absolute path without control characters", () => {
    const read = (value: string) => resolvePreservedLinuxExtraCaCerts({ [PRESERVED_EXTRA_CA_CERTS_ENV]: value });
    assert.equal(read("/etc/ssl/certs/corp-ca.pem"), "/etc/ssl/certs/corp-ca.pem");
    assert.equal(read("relative/ca.pem"), undefined);
    assert.equal(read("/etc/ssl/bad\ncerts.pem"), undefined);
  });
});
