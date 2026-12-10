export type EngineState = "idle" | "working" | "listening" | "done";
type Spring = { snap(value: number): void };
export default class GrokBot {
  constructor(host: Element, options: {
    size: number; extent: number; state: EngineState; color: string; eyeColor: string;
    followPointer: boolean; autonomous: boolean; quietIdle: boolean; mischief: boolean;
    mountArtwork: (bot: GrokBot) => { pose(x: number, y: number, roll: { a:number; phi:number } | null): void; express(name: string): void; round: boolean; eyeTransform(side:number, blink:number): { opacity:number; transform:string } };
  });
  svg: SVGSVGElement;
  gBody: SVGGElement;
  gEyes: SVGGElement;
  eyeL: SVGGElement;
  eyeR: SVGGElement;
  body: SVGPathElement;
  clipPath: SVGPathElement;
  s: { eyeAX: Spring; eyeAY: Spring; eyeScale: Spring };
  setState(state: EngineState): this;
  setExpression(name: string, instant: boolean): this;
  setColor(color: string): this;
  destroy(): void;
}
