// Draws the moving face away from the page's main thread, so a face that moves for hours takes no time from it. One
// worker serves the page and its one moving face. While the slot changes hands it may draw two.
import { FaceMotor } from "./faceMotor.ts";
import type { FromFaceWorker, ToFaceWorker } from "./faceWire.ts";

const motors = new Map<number, FaceMotor>();
const tell = (id: number, type: FromFaceWorker["type"]) => self.postMessage({ id, type } satisfies FromFaceWorker);

self.onmessage = ({ data }: MessageEvent<ToFaceWorker>) => {
  const { id } = data;
  const fail = () => {
    motors.delete(id);
    tell(id, "failed");
  };
  if (data.type === "start") {
    try {
      motors.set(id, new FaceMotor(data.canvas, data.picture, data.inks, data.sheet, () => tell(id, "shown"), () => tell(id, "lost"), fail));
    } catch {
      fail();
    }
    return;
  }
  const motor = motors.get(id);
  if (motor === undefined) return;
  if (data.type === "update") motor.update(data.picture, data.inks, data.sheet);
  else if (data.type === "input") motor.input(data.input);
  else if (data.type === "pause") motor.pause(data.paused);
  else {
    motor.stop();
    motors.delete(id);
  }
};
