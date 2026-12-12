// Tests render screens and components on their own, without the screen module that imports their lazy English group
// (src/i18n/groups, P14-4b), so every group registers before each test file, as in the app once those screens loaded.
// src/i18n/catalogGroups.test.ts proves the app itself imports each group wherever one of its keys is named.
import.meta.glob("../i18n/groups/*.ts", { eager: true });
