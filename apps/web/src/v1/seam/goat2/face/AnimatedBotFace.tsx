import { memo, useLayoutEffect, useRef } from "react";
import { GOAT_BOT_HEAD_PATH } from "@goat/client-runtime/goatBot";
import { faceArt, GOAT_BOT_EYES } from "./faceArt";
import { memberBody, memberEyes, memberShapeId } from "./memberShapes";
import {
  portraitCamera,
  roundedPortrait,
  projectEye,
  ellipsoidMatrix,
  ellipsoidSeat,
  type Point,
  type Roll,
} from "./portraitProjection";
import GrokBot, { type EngineState } from "./vendor/grokbot.js";

const ns = "http://www.w3.org/2000/svg";

// The front portrait uses a single path: the first contour is the round head,
// followed by the two ears and two horns. Only their depth changes during a turn.
const [goatFront, ...goatRearContours] = GOAT_BOT_HEAD_PATH.split(/ (?=M)/);

const goatEyeInk = "var(--goat-face-eyes, var(--background))";

// Convert both GOAT view boxes into the engine's unit sphere. Body and clip must share coordinates.
function mountArtwork(bot: GrokBot, main: boolean, shape: string) {
  const id = memberShapeId(shape);
  const front = main ? goatFront! : memberBody(id);
  const units = main ? "scale(.15) translate(-12 -12)" : "scale(.075) translate(-20 -24)";
  const eyes = main ? GOAT_BOT_EYES : memberEyes(id);
  bot.s.eyeAX.snap(((eyes.left + eyes.right) / 2 - 12) * 0.15);
  bot.s.eyeAY.snap((eyes.y - 12) * 0.15);
  bot.svg.classList.add("size-full!");
  bot.gEyes.setAttribute("data-face-eyes", "");
  if (!main) bot.body.setAttribute("data-part", "body");

  const round = !main && id === "round";
  const member = !main && !round ? roundedPortrait(front, 0.88) : null;
  // Pivot at the shape centre in its original SVG coordinates.
  const cx = main ? 12 : (member?.cx ?? 20),
    cy = main ? 13 : (member?.cy ?? 25);
  const rx = main ? 6.5 : (member?.rx ?? 13.4),
    ry = main ? 7.1 : (member?.ry ?? 13.4);
  const rz = main ? 6.5 : (member?.rz ?? 13.4);
  const factor = main ? 0.15 : 0.075;
  const pivotX = (cx - (main ? 12 : 20)) * factor,
    pivotY = (cy - (main ? 12 : 24)) * factor;
  const seatAt = (eyeX: number) => {
    const x = ((eyeX - 12) * 0.15 - pivotX) / factor,
      y = ((eyes.y - 12) * 0.15 - pivotY) / factor;
    return member ? member.eyeSeat(x, y) : ellipsoidSeat(x, y, rx, ry, rz);
  };
  const leftSeat = seatAt(eyes.left),
    rightSeat = seatAt(eyes.right);
  const rear = main
    ? goatRearContours.map((path, i) => {
        const node = document.createElementNS(ns, "path");
        node.setAttribute("data-goat-feature", i < 2 ? "ear" : "horn");
        node.setAttribute("fill", "currentColor");
        bot.gBody.insertBefore(node, bot.body);
        const mesh = roundedPortrait(path, 0.52);
        const centre: Point = [mesh.cx - cx, mesh.cy - cy, i < 2 ? -1.6 : -0.9];
        return { path, node, mesh, centre };
      })
    : [];
  let camera = portraitCamera(0, 0);
  let lastPose = "";
  for (const path of [bot.body, bot.clipPath]) path.setAttribute("d", front);
  const eyePaths = [bot.eyeL, bot.eyeR].map((group) => {
    const path = document.createElementNS(ns, "path");
    group.appendChild(path);
    return path;
  });
  return {
    round,
    eyeTransform(side: number, blink: number) {
      const p = projectEye(camera, side < 0 ? leftSeat : rightSeat);
      const scale = 0.15;
      return {
        opacity: p.opacity,
        transform: `matrix(${p.a * scale} ${p.b * scale} ${p.c * scale * blink} ${p.d * scale * blink} ${p.x * factor + pivotX} ${p.y * factor + pivotY})`,
      };
    },
    express(name: string) {
      const state =
        name === "focused"
          ? "working"
          : name === "surprised"
            ? "reading"
            : name === "happy"
              ? "finished"
              : "idle";
      const art = faceArt(state, { left: 0, right: 0, y: 0 });
      const contours = (art.eyes || art.strokes).split(/ (?=M)/);
      eyePaths.forEach((path, i) => {
        path.setAttribute("d", contours[i] ?? "");
        path.setAttribute("fill", art.strokes ? "none" : "inherit");
        path.setAttribute(
          "stroke",
          art.strokes ? (bot.eyeL.getAttribute("fill") ?? "currentColor") : "none",
        );
        path.setAttribute("stroke-width", "1.35");
        path.setAttribute("stroke-linecap", "round");
      });
    },
    pose(x: number, y: number, roll: Roll | null) {
      // Sub-pixel spring noise must not rebuild a settled mesh every frame.
      const yaw = Math.round(x * 0.55 * 1000) / 1000,
        pitch = Math.round(y * 0.38 * 1000) / 1000;
      const key = `${yaw}/${pitch}/${roll?.phi ?? 0}/${roll?.a ?? 0}`;
      if (key === lastPose) return;
      lastPose = key;
      camera = portraitCamera(yaw, pitch, roll);
      const neutral = !yaw && !pitch && !roll;
      let d = front,
        transform = units;
      if (!neutral && main) {
        const [a, b, c, e] = ellipsoidMatrix(camera, rx, ry, rz);
        transform += ` translate(${cx} ${cy}) matrix(${a} ${b} ${c} ${e} 0 0) translate(${-cx} ${-cy})`;
      } else if (!neutral && member) {
        d = member.outline(camera, [0, 0, 0]);
        transform += ` translate(${cx} ${cy})`;
      }
      for (const node of [bot.body, bot.clipPath]) {
        node.setAttribute("d", d);
        node.setAttribute("transform", transform);
      }
      for (const { node, path, mesh, centre } of rear) {
        node.setAttribute("d", neutral ? path : mesh.outline(camera, centre));
        node.setAttribute("transform", neutral ? units : `${units} translate(${cx} ${cy})`);
      }
    },
  };
}

export const AnimatedBotFace = memo(function AnimatedBotFace({
  main,
  shape,
  color,
  size,
  state,
}: {
  main: boolean;
  shape: string;
  color: string;
  size: number;
  state: EngineState;
}) {
  const host = useRef<HTMLSpanElement>(null);
  const engine = useRef<GrokBot | null>(null);
  const ink = main ? "currentColor" : color;
  const previous = useRef<EngineState | null>(null);
  useLayoutEffect(() => {
    if (!host.current) return;
    const player = new GrokBot(host.current, {
      size,
      extent: 1.5,
      state: "idle",
      color: ink,
      eyeColor: main ? goatEyeInk : "var(--goat2-bot-face-eyes, white)",
      followPointer: true,
      autonomous: true,
      quietIdle: size < 40,
      mischief: false,
      mountArtwork: (bot) => mountArtwork(bot, main, shape),
    });
    engine.current = player;
    previous.current = null;
    return () => {
      player.destroy();
      engine.current = null;
    };
  }, [ink, main, shape, size]);
  useLayoutEffect(() => {
    if (previous.current === null && state === "done") engine.current?.setExpression("happy", true);
    else if (previous.current !== state) engine.current?.setState(state);
    previous.current = state;
  }, [state, ink, main, shape, size]);
  return (
    <span
      ref={host}
      data-face-engine={state}
      className="block size-full"
      style={{ color: main ? undefined : `color-mix(in srgb, ${color} 85%, black)` }}
    />
  );
});
