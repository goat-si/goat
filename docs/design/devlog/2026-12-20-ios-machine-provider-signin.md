# iOS machine provider sign-in

- Base: `0b8b5f4f68`; RN reference: `262794c8b540`, `apps/mobile/src/features/settings/SettingsEnvironmentDetailRouteScreen.tsx:400,491-504,561-571`.
- Machine detail shows the sibling account sign-in action only for fresh provider data, enabled non-ready providers and an available accounts route. It adds the machine to shared Settings scope before navigating without parameters.
- Preview keeps separate state for `studio` and `mac-studio`; live presentation fields remain unavailable and therefore hidden.
- NOT RUN: Swift build and tests, red/green verification, simulator and CI; the coordinating lane owns these checks.
