# Website (trygoat.ai)

The site has its own repository. Its `DESIGN.md` is canonical for look, copy and
structure. This module covers what someone working in this repository needs to know.

## One idea

GOAT is a quiet tool. It lights up only when it calls you. The app applies that to eight-hour sessions
(`DESIGN.md` §1.3). The site lets a first-time visitor live through one night with it.

| | App | Site |
|---|---|---|
| Hero | The composer | GOAT and the night |
| Variance, motion, density | 3, 2, D8 (mobile D4) | 6, 5, D2 |
| Scroll-driven motion | None | The main control |
| Blue | Needs you, focus, links | Needs you, focus, one data mark |
| Face | `packages/bot-face`, `docs/MOTION.md` | The same outline and eyes, copied into `src/lib/night/goat.ts` |

Site scenes, full-width pills and scroll-driven motion never move into `apps/web`, `apps/desktop` or mobile apps. App
tokens, control order and `INV-01..INV-10` stay as they are.

## What a change here can break there

| You change | Then update on the site |
|---|---|
| Release tag or asset names, feed shape (`docs/RELEASE.md`) | `src/scripts/releases.ts`, `src/scripts/android.ts`, `public/goat2-download/` |
| The TestFlight group or minimum OS of a native app | `src/lib/links.ts`, the device notes in `src/i18n/night.ts` |
| Windows signing or Mac notarization | The device notes in `src/i18n/night.ts` |
| Menu names for machines, devices or pairing | `src/i18n/night.ts` and the steps in `src/lib/seo.ts` |
| Thread store and its model and permission history, terminal core, Pen 2 key exchange | `how.chapters` in `src/i18n/night.ts`. Each chapter links to its source file on `goat2`, so a moved file is a dead link. |
| The supported agents | `src/lib/night/agents.ts` |
| The account deletion flow, its menu names or what it removes | `accountDeletion` in `src/i18n/en.ts` and `ko.ts` |
| Phone setup steps, or a link from an app to `/phone/#ios-pairing` or `/privacy-policy/#operator` | `src/i18n/phone.ts`, and keep those anchors |
| The files in `docs/user-guides` | `GUIDES_2` in `src/lib/links.ts` |
| The face outline or eye projection | `src/lib/night/goat.ts`, `src/scripts/night/face.ts` |

## Before publishing a site change

1. Read the site's `DESIGN.md` and answer its SITE checks.
2. Run `npm run build`, `npm test` and `npx astro check` there, in that order. The tests read the build.
3. Look at every page you changed in Korean and English at 1440, 768, 390 and 320 px and with reduced motion. For the
   home and download pages, also make the release feed fail.
4. Check every technical sentence against this repository. A measured number needs its conditions beside it.
5. Privacy, terms and deletion text states what the code does. Ask the owner before adding a promise.
6. Deploy only with the owner's go-ahead, as the site's README describes.
