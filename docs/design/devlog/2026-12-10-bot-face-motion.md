# GOAT 2 bot face motion

GOAT base `def37a42ed3c1632db5c97104cb2d8b177e4a346`. Motion reference: TeamWicked Orbit ADR 0004 at `8bad49ffa7928977b704f4f8d77af5bf4ec50014`.

[Decision Log]
- 목적과 의도: GOAT 얼굴이 읽거나 일할 때 눈에 이어 몸이 반응하고, 웹에서는 사용자가 가리키는 쪽을 보게 한다.
- 기존 구현 및 제약 조건: 실제 봇 상태, 눈 모양, 접근성 설정과 화면당 하나의 반복 모션을 기존 런타임이 관리한다.
- 검토한 주요 대안: 독립 프레임 루프, 기존 눈 애니메이션 주기에 맞춘 몸체 키프레임.
- 선택한 방식: 몸체 기울기·높이·세로 이동을 공유하고 웹은 Web Animations, 모바일은 React Native Animated로 재생한다.
- 다른 대안 대신 이 방식을 선택한 이유: 추가 패키지나 프레임별 React 렌더 없이 기존 얼굴과 상태 전환에 움직임을 결합할 수 있다.
- 장점, 단점 및 영향: 작은 크기에서도 실루엣을 알아볼 수 있다. 규칙적인 읽기·작업 주기는 유지된다. 웹의 포인터 반응과 완료 점프는 각각 직접 입력과 실제 완료 전환에서만 발생한다.

## Rendering and verification

`packages/bot-face/src/motion.ts` defines the body tracks. The web renderer in
`apps/web/src/v1/seam/goat2/face/` keeps the pointer hit box and waiting badge stationary.
The mobile renderer in `apps/mobile/src/features/goat-bot/MobileFaceLayers.tsx` gives the
main head and selected member presets the same native clock for eye and body movement.
See [Bot motion](../../MOTION.md) for the state mapping.

- Web typecheck passed for both app and v1 seam.
- Web unit coverage includes state/identity, pointer direction, cancellation and completion replay.
- Gallery `/?fake=2D0-1` checked in the app browser. Moving between opposite sides of the same member changed the signs of both the eye perspective and body rotation.
- Mobile component tests ran in jsdom with mocked React Native modules and the installed web Vitest runner. Expo dependencies are absent in this checkout.
- NOT RUN: simulator and full browser E2E. The heavy-build preflight requires a configured kache toolchain on this machine.

### Cursor tracking revision

The initial hover target made a turn read mostly as a head tilt. Each visible awake face now observes
the same window pointer, measures its own fixed centre and projects the direction onto a bounded eye
offset. A shared event listener batches geometry reads before style writes. Scroll and resize update
the gaze even while the cursor is stationary. The eye layer responds in 65 ms and the body's pointer
tilt is capped at 1.35 degrees. In the gallery, moving the cursor between the title and Sizes caption
reversed the vertical eye displacement of three visible faces while the pointer stayed outside them.

The follow-up replaced the single planar eye transform with independent spherical projection.
Each eye starts at its own longitude, moves through the yaw arc, and scales horizontally by the
ratio of the turned and resting tangent widths. GOAT's eye contours and expressions supply the
drawing. Orbit's own `projectSurface` and the independent [Grok Bot animation analysis](https://github.com/ArvinYin1/grokbot-animation-anatomy)
informed the approach. In the live gallery a leftward pointer produced left/right eye width factors
of 0.47/1.12 and a rightward pointer produced 1.14/0.61 on the same face.

### Correcting the difference between cursor tracking and a head turn

The preceding spherical cursor experiment made the eyes change width even during ordinary
pointer movement. The pinned login-screen study applies the pointer as a shared eye offset and
applies surface projection for turn poses. See the [eye placement](https://github.com/blessonism/grok-icon-study/blob/647e9bd7c60290c42a738fad586589b3f36a4680/replica/src/eyes.js)
and [pointer input](https://github.com/blessonism/grok-icon-study/blob/647e9bd7c60290c42a738fad586589b3f36a4680/replica/src/character.js).
This comparison concerns the studied screen and version.

The current GOAT renderer translates the intact eye artwork for pointer gaze. A square-root distance
response eases towards the excursion limit. Blink and activity gestures keep their existing clock.
On the 160 px idle GOAT, moving the cursor 120 px left and right of centre in the running gallery
shifted the eye pair by −10.77 px and +10.77 px with constant height, width and baseline.

### Turning the GOAT and member silhouettes

The eye-only revision kept the entire outline fixed. The owner asked for the head to turn as a
volume. The web renderer now projects five scaled cross-sections of the original cheek or member
path into an SVG mask. GOAT's ears and horns sit behind the cheek, its eyes sit forward, and the
member presets use their own paths. One fill through the mask avoids stacking translucent colours.
The existing page pointer, visibility gates and motion preference still control the pose. There
is no WebGL context or 3D model download. See `BotHeadVolume.tsx` and `faceMotion.css` in the face seam.
The live gallery showed the rear ear and forward eye layers moving in opposite directions under
mirrored input. Web face and agent unit tests passed (12), and the v1 seam typecheck passed.

### Switching web and desktop to the requested upstream engine

[Decision Log]
- 목적과 의도: 공개 데모에서 본 시선과 작업 회전을 실제 GOAT 봇에서 실행한다.
- 기존 구현 및 제약 조건: 상태 판정, 정적 표정, 사용자 색, GOAT 머리 및 멤버 실루엣을 보존한다.
- 검토한 주요 대안: CSS 투영을 계속 조정하거나 MIT SVG 엔진을 프로필 도형에 연결한다.
- 선택한 방식: ThePeeps191/grok-bot-characters의 49bde09a6a2d13b08fa2ddd3a59a6fca2dc69e8e를 웹 소스에 포함하고 GOAT 윤곽·클립·눈 좌표 어댑터를 연결한다.
- 다른 대안 대신 이 방식을 선택한 이유: 스프링, 눈의 구면 회전, 궤도와 완료 동작의 실제 데모 코드를 실행할 수 있다.
- 장점, 단점 및 영향: 오프라인 재현이 가능하다. SVG DOM 엔진은 웹과 Electron에서 사용하며 모바일은 기존 native driver를 사용한다. GOAT 프로필은 작업 중 고유 셰입을 유지한다.

The upstream MIT text is vendored beside the renderer and listed in the release notice config.
Compared the live upstream Working demo to the GOAT gallery. The GOAT and bean use their original
paths, pointer reversal changes spring gaze and horn displacement, and the working member draws
nonempty orbit paths. Unit coverage checks renderer reuse, clipping, profile colour and cleanup.

The gallery preview can select GOAT or any member shape and activity. Tested Working on GOAT and bean in the browser. The five web unit suites passed 57 tests, the face package passed five tests, and the face package and v1 seam typechecks passed.

### Keeping the character and expressions recognizable

The first engine adapter used its default eye dimensions, gap and uniform tilt. This made both eyes
narrow and parallel, and the short horns on the circular head did little to distinguish a goat.
The shared bot artwork now has curved horns, pointed ears, tapered cheeks, a muzzle and a beard.
The SVG runtime uses GOAT's eye paths per expression and the selected profile's eye centres. It applies
blink, surface foreshortening and tumble to those paths. The muzzle and ears move at separate depths.
Static and native renderers consume the same artwork without a second set of paths.

Checked GOAT idle and working and the bean working expression in the web gallery. The small face row
and large preview use the same parts. The mobile component check uses native mocks.

### Restoring the front portrait

The operator identified the pre-redesign straight-on character as the reference. The round head,
two drooping ears, two short horns and paired eyes in `assets/goat2/app-icon-universal.svg` are
the existing `GOAT_BOT_HEAD_PATH` and idle eye art. Static web and mobile draw the original head
directly. The animated head uses the same contours on two depth planes. Gaze starts centred and eye
foreshortening is relative to each eye's resting width. The gallery's GOAT preview uses the original
light-on-charcoal palette and icon framing; production surfaces keep their theme ink.

### Removing the capsule artifact at oblique angles

[Decision Log]
- 목적과 의도: 제공된 정면 GOAT 윤곽을 기준으로 각도를 바꿔도 하나의 입체처럼 보이게 한다.
- 기존 구현 및 제약 조건: 동일한 멤버 윤곽을 앞뒤로 평행 이동해 원 뒤에 두 번째 원이 노출됐다. 작업 회전은 눈과 몸에 별도로 적용됐다.
- 검토한 주요 대안: 복제 경로의 간격 축소, 전용 WebGL 뷰, 기존 SVG에 3D 표면의 투영 윤곽을 표시하는 방법.
- 선택한 방식: round는 구, GOAT 머리는 타원체로 투영한다. 다른 실루엣과 귀·뿔은 원본 경로로 닫힌 표면을 구성하고 보이는 외곽선만 그린다. 눈 위치와 접선도 같은 회전을 적용한다.
- 다른 대안 대신 이 방식을 선택한 이유: 원과 원본 정면 그림을 정확하게 보존하며 기존 SVG·색상·애니메이션 루프를 재사용할 수 있다.
- 장점, 단점 및 영향: 별도 그래픽 의존성이 없다. 자유형 셰입의 측면 깊이는 원화를 바탕으로 정한 모델이며 회전할 때 외곽선 계산이 추가된다.

Verified GOAT and cloud at oblique angles in the gallery. On round, the visible body count stayed
at one and the measured width/height differences were under 0.001 CSS px at left, right and diagonal
gaze. Regression tests cover a full spin on round, the original GOAT paths at rest, both eyes and
closed projected outlines for every preset.

### Opaque theme ink

In the dark welcome view, the ear, horn and head paths all inherited foreground ink with alpha
0.82. Painting two such paths brightened their intersection. The shared web/desktop face now mixes
82% foreground with the theme background to obtain a solid fill before any paths are painted.
Light and dark overlap samples are covered by the face browser regression.
