# Phone Use in session instructions (2026-12-08)

Branch `goat2_phone_use_skill_and_instructions`.

## Problem

The built-in `phone-use` skill (`crates/goat2-host-skills/src/skills/phone_use.rs`) was materialized to
`builtin-skills/phone-use/SKILL.md`, but `compose_session_instructions` never emitted `<phone_use>`, and the
`<screen_code>` routing ladder put `shell/API` first for every surface. Agents drove iPhones, iOS Simulators and
Android emulators with raw `adb shell input/screencap/uiautomator` and `xcrun simctl` instead of `screen.phone()`.

## Decisions

- `SessionSkills.phone_use_skill_path` carries the materialized path; `SessionInstructionsContext` gains
  `phone_use` / `phone_use_skill_path`. `<phone_use>` is emitted only with GOAT tools, `screen.run` listed and
  `phone_use` true, followed by the shared-root `Guide: [r0]/phone-use/SKILL.md (when needed).` pointer.
- `phone_use` is true only when the skill is active **and** a phone engine is attached and device support plus
  agent device access are on for the thread's project (`core::actor::phone_device_access`, the same check as
  `HostPhoneAccessPolicy::check_readiness`). Machines and projects without device access pay zero bytes.
- `SessionCapabilityMask.phone_use_enabled` joins the live capability delta: turning device access on
  mid-session injects `<phone_use>` plus its SKILL.md pointer in `<goat_capability_update>` on the next turn.
- `PHONE_USE_SKILL_CORE` moved to `builtin.rs` so the prompt-budget ratchet measures it with the other resident
  cores (`PROMPT_SKILL_ITEMS`); `phone_use.rs` re-exports it and `PHONE_USE_SKILL_MD` repeats it verbatim (tested).
- Phone-Use-first rule in three places: `PHONE_USE_SKILL_CORE` / `PHONE_USE_SKILL_MD`, `SCREEN_CODE_SKILL_CORE`
  (and the `SCREEN_CODE_SKILL_MD` routing line), and `AGENTS.md` section 8.

## Budget

Full session profiles grow by 688 B each (`prompt_budget.json`: codex 4819 -> 5507); the minimal profile is
unchanged (1004). The `prompt-budget` ratchet ceiling rises by the measured 722 B (18846 -> 19568).
