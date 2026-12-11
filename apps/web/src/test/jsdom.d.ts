// The part of jsdom's API the web tests use (jsdom ships no types and the web has no @types/jsdom): a JSDOM over an
// HTML string whose window is a real DOM window (components/chat/__tests__/visualizeSecurity.test.ts).
declare module "jsdom" {
  export interface ConstructorOptions {
    readonly runScripts?: "dangerously" | "outside-only";
    readonly url?: string;
  }
  export class JSDOM {
    constructor(html?: string, options?: ConstructorOptions);
    readonly window: Window & typeof globalThis;
  }
}
