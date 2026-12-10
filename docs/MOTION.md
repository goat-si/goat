# Bot motion

Bot activity and the face hold come from `packages/v1/client-runtime/src/goatBot/face.ts`.
The main bot uses the original front portrait from `assets/goat2/app-icon-universal.svg`. Its head and eye contours match `packages/v1/client-runtime/src/goatBot/faceHead.ts`. Web and mobile use those paths, and the animated renderer rotates the original rounded head with the four attached ear and horn shapes. Member profiles choose a shape
and colour from `@goat2/bot-face`. The blue needs-you dot remains attached to the avatar box.

## Web and desktop

`apps/web/src/v1/seam/goat2/face/BotFaceV1.tsx` selects the renderer. Visible interactive faces
use the MIT-licensed [Grok Bot Characters engine](https://github.com/ThePeeps191/grok-bot-characters/tree/49bde09a6a2d13b08fa2ddd3a59a6fca2dc69e8e)
via `AnimatedBotFace.tsx`. It mounts one SVG per face and shares a frame loop. The renderer maps GOAT
paths, cheek clip and per-profile eye spacing into the engine's coordinate space. Each animated eye uses its original GOAT state contour, with spring motion and blink applied around its own centre. Pointer direction sets the spring
targets. The pointer springs and working tumble drive one orthographic camera in `portraitProjection.ts`.
The round profile is a sphere with an invariant circular outline, including during squash and roll.
GOAT's head projects as an ellipsoid. Its ears and horns and the other member bodies have closed
surfaces built from scaled rings of the original contours. The renderer extracts the silhouette
edges between front- and back-facing triangles and fills those loops once. At rest it uses the
original SVG paths. Eye centres sit on the same surface and their tangent frames rotate with it.
Back-facing eyes fade out and the visible body outline clips the eyes.

| GOAT state | Visible behaviour |
|---|---|
| Idle | Looks at the pointer. Large faces also glance, blink and breathe at rest. Faces under 40 px settle after pointer activity. |
| Reading | The active face uses the listening expression. |
| Working | The active face focuses, tumbles and runs the coloured orbit trails. Its GOAT silhouette persists during work. |
| Finished | A visible completion triggers the response bounce. Opening a face already finished displays its happy expression. |
| Waiting, failed, sleeping | GOAT's state-specific static facial artwork and status indicators. |

The activity arbiter chooses one reading or working animation, prioritizing header, list and rail.
Other busy faces still show their state. Off-screen faces, hidden pages and either Reduce Motion
setting use static artwork. A renderer releases its SVG, pointer subscription and ticker membership
on unmount. Repeated activity snapshots keep the renderer alive.

Open the local web gallery at `/?fake=2D0-1`. Choose a profile and activity under the 160 px preview. It receives header priority so its Working cycle can be observed above the sample rows.
The package licence is included in the web and desktop third-party notices.

## Native mobile

React Native uses `MobileFaceLayers.tsx` and `@goat2/bot-face/motion` with one native-driver
clock for the body and eyes. Reading scans a line and working blinks and leans.
The focused-screen, visibility, motion preference and single-owner rules govern the cycle.
