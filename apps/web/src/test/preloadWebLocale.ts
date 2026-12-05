// GOAT 2's web catalogs other than English load on first use (src/i18n/index.ts). Korean is the one existing unit
// tests switch to synchronously (setWebLocaleForTest("ko"), document lang "ko-KR"), so it is loaded before each file;
// tests of the other languages wait for their catalog like the app does (src/i18n/languageSwitch.screen.test.tsx).
import { loadWebLocale } from "../i18n/index.ts";

await loadWebLocale("ko");
