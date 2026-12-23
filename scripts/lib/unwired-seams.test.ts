import test from "node:test";
import assert from "node:assert/strict";

import { analyzePlaceholderSource, analyzeRustSource } from "./ratchet-source.ts";
import {
  DEVICE_TYPES,
  PHONE_ADAPTER_DIRS,
  PHONE_ADAPTER_FILES,
  PHONE_PORT,
  PHONE_PROTOCOL,
  SCREEN_PRELUDE,
  SESSION_INSTRUCTIONS,
  SKILL_BUILTIN,
  SKILL_SET_ENABLED,
  SUBSCRIBE_DIR,
  SUBSCRIBE_FILE,
  auditBuiltinSkillCoreWiring,
  auditDeviceActionAndFrameParity,
  auditPhoneCommandWiring,
  auditTsOrphanExportsAndStubs,
  baselineFrom,
  evaluateSeams,
  macroPartVariants,
  NATIVE_ONLY_CLIENT_FRAMES,
  PEER_ONLY_HOST_FRAMES,
  STAGED_CLIENT_FRAMES,
  isShippedClientCode,
  updateBaseline,
  variantTag,
  type SeamRepo,
  type SeamResult,
} from "./unwired-seams.ts";

const repoOf = (files: Record<string, string>): SeamRepo => ({ files: Object.keys(files).sort(), read: (file) => files[file] });

// ---------- Seam A ----------

const phoneFiles = (extra: { port?: string; prelude?: string; engine?: string } = {}): Record<string, string> => ({
  [PHONE_PROTOCOL]: [
    "#[serde(tag = \"type\", rename_all = \"snake_case\")]",
    "pub enum PhoneCommand {",
    "    /// Read the screen.",
    "    Observe,",
    "    Tap {",
    "        #[serde(rename = \"refId\", alias = \"ref\")]",
    "        ref_id: String,",
    "    },",
    "    Fill { text: String },",
    "    Shake,",
    "}",
    "impl PhoneCommand {",
    "    pub const fn method_name(&self) -> &'static str {",
    "        match self {",
    "            Self::Observe => \"phone.observe\",",
    "            Self::Tap { .. } => \"phone.tap\",",
    "            Self::Fill { .. } => \"phone.fill\",",
    "            Self::Shake => \"phone.shake\",",
    "        }",
    "    }",
    "}",
  ].join("\n"),
  [PHONE_ADAPTER_FILES[0] ?? ""]: "fn a(c: PhoneCommand) { match c { PhoneCommand::Observe => {} PhoneCommand::Tap { .. } | PhoneCommand::Fill { .. } => {} _ => {} } }",
  [PHONE_ADAPTER_FILES[1] ?? ""]: extra.engine ?? "// PhoneCommand::Shake in a comment\nfn s() -> &'static str { \"PhoneCommand::Shake\" }\n#[cfg(test)]\nmod tests { fn t() { let _ = PhoneCommand::Shake; } }",
  [PHONE_PORT]: "fn name(m: PhoneMethod) -> &'static str { match m { PhoneMethod::A => \"phone_observe\", PhoneMethod::B => \"phone_tap\", PhoneMethod::C => \"phone_type\"" + (extra.port ?? "") + " } }",
  [SCREEN_PRELUDE]: "const p = { observe: () => phoneCall('phone_observe', {}), tap: (t) => phoneCall('phone_tap', t), type: (t) => phoneCall(\"phone_type\", t) };" + (extra.prelude ?? ""),
});

test("phone-command-wiring reports a PhoneCommand variant missing from each layer, and passes once it is wired", () => {
  assert.deepEqual(auditPhoneCommandWiring(repoOf(phoneFiles())), [
    "adapter:Shake",
    "screen_run:Shake (phone_shake)",
    "prelude:Shake (phone_shake)",
  ]);
  const wired = phoneFiles({
    engine: "fn s(c: PhoneCommand) { if let PhoneCommand::Shake = c {} }",
    port: ", PhoneMethod::D => \"phone_shake\"",
    prelude: " const s = () => phoneCall('phone_shake', {});",
  });
  assert.deepEqual(auditPhoneCommandWiring(repoOf(wired)), []);
});

test("phone-command-wiring reads adapter and engine submodules, but not their test files", () => {
  const wiredElsewhere = {
    port: ", PhoneMethod::D => \"phone_shake\"",
    prelude: " const s = () => phoneCall('phone_shake', {});",
  };
  const inTests = { ...phoneFiles(wiredElsewhere), [PHONE_ADAPTER_DIRS[0] + "tests.rs"]: "fn t(c: PhoneCommand) { if let PhoneCommand::Shake = c {} }" };
  assert.deepEqual(auditPhoneCommandWiring(repoOf(inTests)), ["adapter:Shake"]);
  const inSubmodule = { ...phoneFiles(wiredElsewhere), [PHONE_ADAPTER_DIRS[0] + "actions.rs"]: "fn a(c: PhoneCommand) { if let PhoneCommand::Shake = c {} }" };
  assert.deepEqual(auditPhoneCommandWiring(repoOf(inSubmodule)), []);
});

// ---------- Seam B ----------

const skillFiles = (sessionUse: string, validatorExtra = ""): Record<string, string> => ({
  [SKILL_BUILTIN]: [
    "pub const SCREEN_CODE_SKILL_CORE: &str = \"<screen_code>\";",
    "pub const NEW_THING_SKILL_CORE: &str = \"<new_thing>\";",
    "pub fn computer_use_skill_core(p: Os) -> String { String::new() }",
    "pub fn computer_use_skill_core_for_current_os() -> String { computer_use_skill_core(Os::Mac) }",
    "pub const EXTRA_NAMED_BUILT_IN_SKILLS: &[(&str, &str, &str)] = &[(\"new-thing\", \"New Thing\", \"Built in.\")];",
    "pub fn is_registered_built_in_skill_name(name: &str) -> bool { parse_built_in_skill(name).is_some() || matches!(name, \"new-thing\") }",
    "pub fn parse_built_in_skill(name: &str) -> Option<S> { match name { \"screen-code\" => Some(S::A), \"computer-use\" => Some(S::B), _ => None } }",
  ].join("\n"),
  [SKILL_SET_ENABLED]: "pub fn validate_skill_set_enabled(name: &str, scope: Option<&str>) -> Result<(), String> { match scope { Some(\"built_in\") => { if parse_built_in_skill(name).is_none()" + validatorExtra + " { return Err(\"Unknown built-in skill. Expected one of: screen-code.\".into()); } Ok(()) } _ => Ok(()) } }",
  [SESSION_INSTRUCTIONS]: "use crate::skills::builtin::{NEW_THING_SKILL_CORE, SCREEN_CODE_SKILL_CORE};\nfn f(out: &mut String) { out.push_str(SCREEN_CODE_SKILL_CORE); out.push_str(&computer_use_skill_core_for_current_os());" + sessionUse + " }\n#[cfg(test)]\nmod tests { fn t() { let _ = NEW_THING_SKILL_CORE; } }",
});

test("builtin-skill-core-wiring groups core declarations by skill and ignores imports and tests as session wiring", () => {
  assert.deepEqual(auditBuiltinSkillCoreWiring(repoOf(skillFiles(""))), ["set_enabled:new-thing", "session:new-thing"]);
  const wired = skillFiles(" out.push_str(NEW_THING_SKILL_CORE);", " && !is_registered_built_in_skill_name(name)");
  assert.deepEqual(auditBuiltinSkillCoreWiring(repoOf(wired)), []);
});

test("builtin-skill-core-wiring reads the BUILT_IN_SKILL_REGISTRY slugs through canonical_built_in_skill_name", () => {
  const files = skillFiles(" out.push_str(NEW_THING_SKILL_CORE);");
  files[SKILL_BUILTIN] = [
    "pub const SCREEN_CODE_SKILL_CORE: &str = \"<screen_code>\";",
    "pub const NEW_THING_SKILL_CORE: &str = \"<new_thing>\";",
    "pub fn computer_use_skill_core(p: Os) -> String { String::new() }",
    "pub fn computer_use_skill_core_for_current_os() -> String { computer_use_skill_core(Os::Mac) }",
    "pub const BUILT_IN_SKILL_REGISTRY: &[BuiltInSkillEntry] = &[",
    "    BuiltInSkillEntry { slug: \"screen-code\", kind: K::Capability, description: \"Run cells.\" },",
    "    BuiltInSkillEntry { slug: \"computer-use\", kind: K::Capability, description: \"Operate apps.\" },",
    "    BuiltInSkillEntry { slug: \"new-thing\", kind: K::Named, description: \"New.\" },",
    "];",
    "pub fn built_in_skill_entry(name: &str) -> Option<&'static BuiltInSkillEntry> { BUILT_IN_SKILL_REGISTRY.iter().find(|e| e.slug == name.trim()) }",
    "pub fn canonical_built_in_skill_name(name: &str) -> Option<&'static str> { built_in_skill_entry(name).map(|e| e.slug) }",
    "pub fn is_registered_built_in_skill_name(name: &str) -> bool { BUILT_IN_SKILL_REGISTRY.iter().any(|e| e.slug == name) }",
  ].join("\n");
  files[SKILL_SET_ENABLED] =
    "pub fn validate_skill_set_enabled(name: &str, scope: Option<&str>) -> Result<(), String> { match scope { Some(\"built_in\") => { if canonical_built_in_skill_name(name).is_none() { return Err(\"Unknown built-in skill.\".into()); } Ok(()) } _ => Ok(()) } }";
  assert.deepEqual(auditBuiltinSkillCoreWiring(repoOf(files)), []);
  // A slug missing from the registry is still reported in both layers.
  files[SKILL_BUILTIN] = files[SKILL_BUILTIN].replace(/.*"new-thing".*\n/u, "");
  assert.deepEqual(auditBuiltinSkillCoreWiring(repoOf(files)), ["registry:new-thing", "set_enabled:new-thing"]);
});

// ---------- Seam C ----------

const exemptClientTags = [...Object.keys(NATIVE_ONLY_CLIENT_FRAMES), ...Object.keys(STAGED_CLIENT_FRAMES)];
const exemptClientVariants = exemptClientTags.map((tag) => tag.replace(/(?:^|_)(\w)/gu, (_, c: string) => c.toUpperCase()));

const frameFiles = (rust: string, ts: string): Record<string, string> => ({
  [DEVICE_TYPES]: "#[serde(tag = \"type\", rename_all = \"camelCase\")]\npub enum DeviceActionInput {\n    #[serde(rename_all = \"camelCase\")]\n    SetAppearance { device_id: String },\n    Shake { device_id: String },\n}\nimpl DeviceActionInput { pub fn device_id(&self) -> &str { match self { Self::SetAppearance { device_id } | Self::Shake { device_id } => device_id } } }",
  [SUBSCRIBE_DIR + "client_frame_a.rs"]: "macro_rules! client_frame_a {\n    ($($variants:tt)*) => {\n        client_frame_enum! {\n            $($variants)*\n            /// Ping the host.\n            Ping { req_id: String },\n            #[serde(rename = \"hello_there\")]\n            Hello {},\n        }\n    };\n}",
  [SUBSCRIBE_DIR + "client_frame_exempt.rs"]:
    "macro_rules! client_frame_exempt {\n    ($($variants:tt)*) => {\n        client_frame_a! {\n            $($variants)*\n" +
    exemptClientVariants.map((name) => "            " + name + " { req_id: String },\n").join("") + "        }\n    };\n}",
  "crates/x/src/exempt.rs": exemptClientVariants.map((name) => "fn on_" + name.toLowerCase() + "(f: ClientFrame) -> bool { matches!(f, ClientFrame::" + name + " { .. }) }").join("\n"),
  [SUBSCRIBE_DIR + "host_frame_a.rs"]: "macro_rules! host_frame_a {\n    ($($variants:tt)*) => {\n        host_frame_enum! {\n            $($variants)*\n            Pong {},\n            CardsChanged { cards: Vec<u8> },\n            Built { at: (u8, u8) },\n            MeshHello { hello: u8 },\n        }\n    };\n}",
  [SUBSCRIBE_FILE]: "impl HostFrame { pub fn built() -> Self { Self::Built { at: (0, 0) } } }",
  "crates/x/src/peer.rs": "fn hello() -> HostFrame { HostFrame::MeshHello { hello: 1 } }",
  "crates/x/src/lib.rs": "fn h(f: ClientFrame) { match f { ClientFrame::Ping { .. } => send(HostFrame::Pong {}), _ => {} } let _ = HostFrame::built(); let a = DeviceActionInput::SetAppearance { device_id: d }; push(\"{\\\"type\\\":\\\"cards_changed\\\"}\"); }" + rust,
  "crates/x/src/lib_tests.rs": "fn t() { let _ = ClientFrame::Hello {}; let _ = DeviceActionInput::Shake { device_id: d }; }",
  "apps/web/src/client.ts": "send({ type: \"ping\" }); if (f.type === 'pong' || f.type === \"cards_changed\" || f.type === \"built\") {} act({ type: \"setAppearance\" });" + ts,
  "apps/web/src/client.test.ts": "send({ type: \"hello_there\" }); act({ type: \"shake\" });",
  "packages/contracts-rs/src/generated/HostFrame.ts": "type T = \"hello_there\" | \"shake\";",
});

test("frame parts list the variants they append and honor serde renames", () => {
  const variants = macroPartVariants(frameFiles("", "")[SUBSCRIBE_DIR + "client_frame_a.rs"] ?? "");
  assert.deepEqual(variants.map((v) => [v.name, variantTag(v, "snake")]), [["Ping", "ping"], ["Hello", "hello_there"]]);
});

test("device-action-and-frame-parity reports variants no production Rust or shipped TS uses", () => {
  assert.deepEqual(auditDeviceActionAndFrameParity(repoOf(frameFiles("", ""))), [
    "rust:device_action:Shake",
    "ts:device_action:shake",
    "rust:client_frame:Hello",
    "ts:client_frame:hello_there",
  ]);
  const wired = frameFiles(" fn s() { let _ = DeviceActionInput::Shake { device_id: d }; let _ = ClientFrame::Hello {}; }", " act({ type: \"shake\" }); send({ type: \"hello_there\" });");
  assert.deepEqual(auditDeviceActionAndFrameParity(repoOf(wired)), []);
});

test("the GOAT 2 runtime under packages/client-runtime/src/goat2 counts as shipped client code, its testing doubles do not", () => {
  assert.equal(isShippedClientCode("packages/client-runtime/src/goat2/fleetFeed.ts"), true);
  assert.equal(isShippedClientCode("packages/client-runtime/src/goat2/testing/hostDouble.ts"), false);
  assert.equal(isShippedClientCode("packages/client-runtime/src/goat2/fleetFeed.test.ts"), false);
  assert.equal(isShippedClientCode("packages/client-runtime/src/state/launchFold.ts"), false);
  const files = frameFiles(" fn s() { let _ = DeviceActionInput::Shake { device_id: d }; let _ = ClientFrame::Hello {}; }", " act({ type: \"shake\" });");
  files["packages/client-runtime/src/goat2/session.ts"] = "wire.subscribe({ type: \"hello_there\" });";
  assert.deepEqual(auditDeviceActionAndFrameParity(repoOf(files)), []);
  delete files["packages/client-runtime/src/goat2/session.ts"];
  files["packages/client-runtime/src/goat2/testing/hostDouble.ts"] = "send({ type: \"hello_there\" });";
  assert.deepEqual(auditDeviceActionAndFrameParity(repoOf(files)), ["ts:client_frame:hello_there"]);
});

test("a peer-only host frame needs no shipped TS use but still needs production Rust, and a stale exemption is reported", () => {
  assert.ok((PEER_ONLY_HOST_FRAMES.mesh_hello ?? "").length > 0, "mesh_hello carries a rationale");
  const files = frameFiles(" fn s() { let _ = DeviceActionInput::Shake { device_id: d }; let _ = ClientFrame::Hello {}; }", " act({ type: \"shake\" }); send({ type: \"hello_there\" });");
  assert.deepEqual(auditDeviceActionAndFrameParity(repoOf(files)), []);
  delete files["crates/x/src/peer.rs"];
  assert.deepEqual(auditDeviceActionAndFrameParity(repoOf(files)), ["rust:host_frame:MeshHello"]);
  files[SUBSCRIBE_DIR + "host_frame_a.rs"] = (files[SUBSCRIBE_DIR + "host_frame_a.rs"] ?? "").replace("MeshHello { hello: u8 },", "");
  assert.deepEqual(auditDeviceActionAndFrameParity(repoOf(files)), ["stale:host_frame:mesh_hello"]);
});

test("an exempt client frame needs production Rust, and its exemption ends when the frame goes or shipped TS uses it", () => {
  for (const reason of [...Object.values(NATIVE_ONLY_CLIENT_FRAMES), ...Object.values(STAGED_CLIENT_FRAMES)]) assert.ok(reason.length > 0);
  const rust = " fn s() { let _ = DeviceActionInput::Shake { device_id: d }; let _ = ClientFrame::Hello {}; }";
  const ts = " act({ type: \"shake\" }); send({ type: \"hello_there\" });";
  assert.deepEqual(auditDeviceActionAndFrameParity(repoOf(frameFiles(rust, ts))), []);

  const unhandled = frameFiles(rust, ts);
  delete unhandled["crates/x/src/exempt.rs"];
  assert.deepEqual(auditDeviceActionAndFrameParity(repoOf(unhandled)), exemptClientVariants.map((name) => "rust:client_frame:" + name));

  const stale = exemptClientTags.map((tag) => "stale:client_frame:" + tag);
  const sent = frameFiles(rust, ts + exemptClientTags.map((tag) => " send({ type: \"" + tag + "\" });").join(""));
  assert.deepEqual(auditDeviceActionAndFrameParity(repoOf(sent)), stale);
  const gone = frameFiles(rust, ts);
  delete gone[SUBSCRIBE_DIR + "client_frame_exempt.rs"];
  assert.deepEqual(auditDeviceActionAndFrameParity(repoOf(gone)), stale);
});

// ---------- Seam D ----------

test("ts-orphan-exports-and-stubs reports exports only tests use and not-implemented throws", () => {
  const files = {
    "apps/web/src/lib.ts": [
      "export function used() {}",
      "export function onlyTests() {}",
      "export const selfUsed = 1;",
      "const y = selfUsed;",
      "export default function d() {}",
      "export type Shape = { a: 1 };",
      "export async function stub() { throw new Error(\"Thing is not implemented yet\"); }",
    ].join("\n"),
    "apps/web/src/main.ts": "import { used, stub } from \"./lib\";\nused();",
    "apps/web/src/lib.test.ts": "import { onlyTests } from \"./lib\";\nonlyTests();",
  };
  assert.deepEqual(auditTsOrphanExportsAndStubs(repoOf(files)).sort(), [
    "orphan:apps/web/src/lib.ts#onlyTests",
    "stub:apps/web/src/lib.ts#Thing is not implemented yet",
  ]);
});

test("placeholder ratchet counts contractions of 'not available yet' in TS and Rust", () => {
  const ts = analyzePlaceholderSource(
    "apps/web/src/device/Tab.tsx",
    "export const a = \"Device view for threads on other machines isn't available yet.\";\nexport const b = <p>Exports aren\u2019t available yet</p>;\nexport const c = \"Not available yet\";",
  );
  assert.deepEqual(ts.map((f) => [f.line, f.detail]), [[1, "isn't available yet"], [2, "aren\u2019t available yet"], [3, "Not available yet"]]);
  const rust = analyzeRustSource("crates/a/src/lib.rs", "fn f() -> &'static str { \"Remote search isn't available yet\" }");
  assert.deepEqual(rust.filter((f) => f.ratchet === "unwired-stub-placeholders").map((f) => f.detail), ["isn't available yet"]);
});

// ---------- Ratchet ----------

const results = (items: string[]): SeamResult[] => [
  { id: "phone-command-wiring", items },
  { id: "builtin-skill-core-wiring", items: [] },
  { id: "device-action-and-frame-parity", items: [] },
  { id: "ts-orphan-exports-and-stubs", items: [] },
];

test("the baseline fails a rise or a swapped-in item, reports a fall, and never rises on update", () => {
  const baseline = baselineFrom(results(["prelude:A"]), "abc");
  const status = (items: string[]) => evaluateSeams(results(items), baseline)[0];
  assert.equal(status(["prelude:A"])?.status, "pass");
  assert.equal(status([])?.status, "improved");
  assert.deepEqual(status(["prelude:A", "prelude:B"])?.added, ["prelude:B"]);
  assert.equal(status(["prelude:A", "prelude:B"])?.status, "fail");
  assert.equal(status(["prelude:B"])?.status, "fail");
  assert.throws(() => updateBaseline(results(["prelude:A", "prelude:B"]), baseline), /refusing to raise the baseline for phone-command-wiring \(1 -> 2, new: prelude:B\)/u);
  assert.deepEqual(updateBaseline(results([]), baseline).seams["phone-command-wiring"], { count: 0, description: baseline.seams["phone-command-wiring"].description, items: [] });
  assert.throws(() => updateBaseline(results(["prelude:B"]), baseline), /refusing to raise the baseline for phone-command-wiring \(1 -> 1, new: prelude:B\)/u);
});

