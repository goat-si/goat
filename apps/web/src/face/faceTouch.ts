// What the pointer does to a hero face (PRD 2026-12-23-bot-face-3d, section 3.5). Part of the lazy chunk of liveFace.ts.
import type { FaceSeat } from "./faceStage.ts";

/** A pointer this close, in face widths from the middle, draws the bot's look. */
const NEAR = 1.8;
const LOOK_MS = 1400;
/** Movement that makes a press a drag. */
const DRAG_PX = 5;
/** What already does something on a click keeps its click, and the face in it is not dragged. */
const TAKES_CLICKS = 'button, a[href], label, summary, input, [role="button"], [role="link"], [role="option"], [role="tab"], [role="switch"], [role^="menuitem"]';

export function wireTouch(seat: FaceSeat, element: HTMLElement): () => void {
  const free = element.closest(TAKES_CLICKS) === null;
  let over = false;
  let press: { readonly id: number; x: number; y: number; at: number; dragged: boolean } | null = null;

  const hover = (on: boolean) => {
    if (over === on) return;
    over = on;
    const tell = () => seat.touch((face) => face.input("setHover", over));
    if (on) tell();
    // Leaving is no new input: it only ends the round eyes.
    else seat.request((face) => face.input("setHover", false));
  };

  const onMove = (event: PointerEvent) => {
    if (press !== null && event.pointerId === press.id) {
      // The release went to something else, such as a menu.
      if (event.buttons === 0) letGo();
      else drag(event);
      return;
    }
    if (event.pointerType === "touch") return;
    const box = element.getBoundingClientRect();
    const x = (event.clientX - box.left) / box.width - 0.5;
    const y = (event.clientY - box.top) / box.height - 0.5;
    const distance = Math.hypot(x, y);
    // A dialog may lie over the face. Then the pointer is on that, wherever it is.
    const inside = Math.abs(x) <= 0.5 && Math.abs(y) <= 0.5 && event.target instanceof Node && (element.contains(event.target) || event.target.contains(element));
    hover(inside && seat.awake);
    if (inside) seat.touch((face) => face.input("lookAt", x, -y, LOOK_MS));
    // A pointer that only passes by does not take the slot from a bot that works.
    else if (distance < NEAR && seat.moving) seat.request((face) => face.input("lookAt", x, -y, LOOK_MS));
  };

  const drag = (event: PointerEvent) => {
    if (press === null) return;
    const dx = event.clientX - press.x;
    const dy = event.clientY - press.y;
    if (!press.dragged) {
      // On a touch screen only a sideways start is a drag. The browser scrolls the page for the others.
      if (Math.hypot(dx, dy) < DRAG_PX || (event.pointerType === "touch" && Math.abs(dy) >= Math.abs(dx))) return;
      press.dragged = true;
      element.setPointerCapture?.(event.pointerId);
      seat.touch((face) => {
        face.held = true;
        face.input("dragStart");
      });
    }
    const { timeStamp } = event;
    const past = timeStamp - press.at;
    press.x = event.clientX;
    press.y = event.clientY;
    press.at = timeStamp;
    seat.touch((face) => face.input("dragBy", dx, dy, past));
  };

  const onDown = (event: PointerEvent) => {
    if (event.button !== 0 || !event.isPrimary) return;
    letGo();
    press = { id: event.pointerId, x: event.clientX, y: event.clientY, at: event.timeStamp, dragged: false };
  };

  const end = (event: PointerEvent) => {
    if (press === null || event.pointerId !== press.id) return;
    const { dragged } = press;
    letGo();
    if (!dragged && event.type === "pointerup") seat.touch((face) => face.input("tap"));
  };

  /** Ends the press, and the drag if it was one. */
  const letGo = () => {
    const dragged = press?.dragged === true;
    press = null;
    if (!dragged) return;
    seat.touch((face) => {
      face.held = false;
      face.input("dragEnd");
    });
  };

  // On a touch screen the part under the finger has the pointer first, and loses it when the face takes it for a drag.
  const onLost = (event: PointerEvent) => {
    if (event.target === element) letGo();
  };

  // One listener on the page serves near, over and drag. A pointer that leaves the window ends the hover.
  document.addEventListener("pointermove", onMove, { passive: true });
  const onLeave = () => hover(false);
  document.documentElement.addEventListener("pointerleave", onLeave);
  if (free) {
    element.dataset.faceTouch = "";
    element.addEventListener("pointerdown", onDown);
    element.addEventListener("lostpointercapture", onLost);
    document.addEventListener("pointerup", end);
    document.addEventListener("pointercancel", end);
  }
  return () => {
    document.removeEventListener("pointermove", onMove);
    document.documentElement.removeEventListener("pointerleave", onLeave);
    delete element.dataset.faceTouch;
    element.removeEventListener("pointerdown", onDown);
    element.removeEventListener("lostpointercapture", onLost);
    document.removeEventListener("pointerup", end);
    document.removeEventListener("pointercancel", end);
  };
}
