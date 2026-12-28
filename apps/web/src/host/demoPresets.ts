// Demo presets (`?fake=<scene>&demo=a,b`, #4675): the demo-host states the e2e specs reach through
// window.__goat2FakeHost hooks, reachable by navigation alone, so a browser that only navigates and clicks (GOAT's
// built-in tab, a person's browser) can check them too. Fake host only: loaded with ./demoHost.ts, never in a build
// that talks to a real host.
import { demoFleetSnapshot } from "./demoFleetMachines.ts";
import type { FakeHost } from "./fakeHost.ts";
import { FakeOnePassword } from "./fake-host/onePasswordScene.ts";

/** Each preset, the hook it calls and the one group it belongs to: presets of one group would hide each other. */
const PRESETS = {
  phones: { group: "phones", apply: (fake: FakeHost) => fake.servePhones() },
  "phone-scan": {
    group: "phones",
    apply: (fake: FakeHost) => {
      fake.servePhones();
      fake.scanPhoneInvitesAutomatically({ name: "Demo iPhone", platform: "iOS", code: "482913" });
    },
  },
  "machine-check": {
    group: "phones",
    apply: (fake: FakeHost) => {
      fake.servePhones();
      fake.showMachineCheck({ runId: "demo-check", phoneName: "Demo iPhone", code: "482913", expiresAt: Date.now() + 120_000 });
    },
  },
  "one-password": {
    group: "secrets",
    apply: (fake: FakeHost) => {
      fake.enableSecretsScene();
      fake.serveOnePassword(
        new FakeOnePassword(
          [
            { id: "home", label: "Home", account: "my.1password.com" },
            { id: "work", label: "Work", account: "team.1password.com", vault: "Dev" },
          ],
          { work: [{ kind: "project", name: "Website" }, { kind: "mcp_server", name: "search" }] },
        ),
      );
    },
  },
  "vault-fence": {
    group: "secrets",
    apply: (fake: FakeHost) => {
      fake.enableSecretsScene();
      fake.serveVaultFence({
        enforced: 2,
        notEnforced: [{ threadId: "review", title: "Review the docs", message: "The Vault fence is for sessions with full access. This session runs in the sandbox of its own access mode, and GOAT asks you before it uses a saved secret." }],
      });
    },
  },
  lan: { group: "lan", apply: (fake: FakeHost) => fake.serveLanConnections({ setting: true }) },
  "lan-off": { group: "lan", apply: (fake: FakeHost) => fake.serveLanConnections({ setting: false }) },
  "lan-relayless": { group: "lan", apply: (fake: FakeHost) => fake.serveLanConnections({ relayless: true, setting: true }) },
  fleet: { group: "fleet", apply: (fake: FakeHost) => fake.showFleetSnapshot(demoFleetSnapshot()) },
  "fleet-rows": {
    group: "fleet",
    apply: (fake: FakeHost) => fake.showFleetRows([{ name: "Full Mac", loadPerCore: 1, memoryShare: 1 }, { name: "Quiet Mac", loadPerCore: 0.07, memoryShare: 0.07 }]),
  },
  "identity-alerts": { group: "fleet", apply: (fake: FakeHost) => fake.raiseIdentityAlerts() },
  cloud: { group: "cloud", apply: (fake: FakeHost) => { fake.serveCloudAgents(); } },
  "external-jobs": {
    group: "jobs",
    apply: (fake: FakeHost) => {
      fake.serveExternalJobs();
      fake.enableArtifacts().seed({
        machine: null, artifactId: "xj-plan", title: "Billing move plan", kind: "markdown", projectId: "goat", threadId: "xj-done-0", createdAtMs: Date.parse("2026-12-24T00:00:00Z"),
        texts: ["# Billing move plan\n\n1. Port the reads\n2. Port the writes\n3. Remove the old client\n"],
      });
    },
  },
  // Routines on five computers: two and four routines, none, one offline and one that runs an older GOAT 2.
  routines: { group: "fleet", apply: (fake: FakeHost) => { fake.serveRoutines(); } },
  "project-servers": { group: "servers", apply: (fake: FakeHost) => { fake.serveProjectServers(); } },
  models: { group: "models", apply: (fake: FakeHost) => fake.serveRichModelCatalog() },
} as const satisfies Record<string, { readonly group: "phones" | "lan" | "fleet" | "models" | "secrets" | "cloud" | "jobs" | "servers"; readonly apply: (fake: FakeHost) => void }>;

export type DemoPreset = keyof typeof PRESETS;
export const DEMO_PRESET_NAMES = Object.keys(PRESETS) as ReadonlyArray<DemoPreset>;

const isPreset = (name: string): name is DemoPreset => Object.hasOwn(PRESETS, name);

/** The `demo=` list: known presets in order (each once) and the names that are not presets. */
export function parseDemoPresets(raw: string | null): { readonly presets: DemoPreset[]; readonly unknown: string[] } {
  const presets: DemoPreset[] = [];
  const unknown: string[] = [];
  for (const name of (raw ?? "").split(",").map((part) => part.trim()).filter((part) => part !== "")) {
    if (!isPreset(name)) unknown.push(name);
    else if (!presets.includes(name)) presets.push(name);
  }
  return { presets, unknown };
}

/** Puts the fake host into the `demo=` presets' states, or throws why it cannot: an unknown name, two presets of one
 * group, a fleet preset on a scene that already serves its own fleet, or presets without a `?fake=` scene. */
export function applyDemoPresets(fake: FakeHost, raw: string | null, fakeScene: string | null): void {
  if (raw === null) return;
  const { presets, unknown } = parseDemoPresets(raw);
  const valid = `Valid presets: ${DEMO_PRESET_NAMES.join(", ")}.`;
  if (unknown.length > 0) throw new Error(`Unknown demo preset "${unknown[0]}". ${valid}`);
  if (presets.length === 0) return;
  if (fakeScene === null) throw new Error("demo= presets need a fake host scene: add ?fake=1 to the address.");
  const byGroup = new Map<string, DemoPreset>();
  for (const preset of presets) {
    const group = PRESETS[preset].group;
    const other = byGroup.get(group);
    if (other !== undefined) throw new Error(`Demo presets "${other}" and "${preset}" cannot be combined: pick one.`);
    byGroup.set(group, preset);
  }
  const fleetPreset = byGroup.get("fleet");
  if (fleetPreset !== undefined && fake.hasFleetOverride()) {
    throw new Error(`Demo preset "${fleetPreset}" cannot be used on the "${fakeScene}" scene: it serves its own fleet.`);
  }
  for (const preset of presets) PRESETS[preset].apply(fake);
}
