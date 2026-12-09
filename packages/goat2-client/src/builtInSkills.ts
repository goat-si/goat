// Built-in skill registry shared by web and phone (P3-1), typed by the generated BuiltInSkillName.
// Labels and descriptions stay in each app's i18n catalog.
//
// The table mirrors the host: capability skills are delivered into a session when their gate holds
// (crates/goat2-host-skills/src/skills/builtin.rs build_session_skills); named skills carry a
// $-invocable body (named_built_in_skill_body_by_name). BuiltInSkillName is generated from the
// Rust enum behind BUILT_IN_SKILL_REGISTRY, so the satisfies clause below stops compiling until a
// new built-in skill has an entry here.
import type { BuiltInSkillName } from "@goat2/contracts-rs";

export interface BuiltInSkillSpec {
  readonly name: BuiltInSkillName;
  /** Delivered as a session capability when its host gate holds. */
  readonly capability: boolean;
  /** Has a body an agent or a person can invoke as $<name>. */
  readonly named: boolean;
}

const SPECS = {
  "computer-use": { capability: true, named: false },
  browser: { capability: true, named: false },
  "screen-code": { capability: true, named: false },
  "goat-discipline": { capability: false, named: true },
  "goat-docs": { capability: false, named: true },
  "code-mode": { capability: true, named: false },
  "phone-use": { capability: true, named: true },
  artifacts: { capability: true, named: false },
} as const satisfies Record<BuiltInSkillName, Omit<BuiltInSkillSpec, "name">>;

/** Every built-in skill in the Rust enum's order (crates/goat2-contracts/src/skills_mcp.rs). */
export const BUILT_IN_SKILLS: ReadonlyArray<BuiltInSkillSpec> = (
  Object.keys(SPECS) as BuiltInSkillName[]
).map((name) => ({ name, ...SPECS[name] }));

export function isBuiltInSkillName(value: string): value is BuiltInSkillName {
  return Object.prototype.hasOwnProperty.call(SPECS, value);
}

/** Whether a composer message may invoke this built-in skill as $<name> (the named skills). */
export function isMessageInvocableBuiltInSkill(name: string): boolean {
  return isBuiltInSkillName(name) && SPECS[name].named;
}
