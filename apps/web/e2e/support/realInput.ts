// discipline-allow: test-bloat-ratio The real input of a person for the suites of GOAT Apps in the desktop window, which drive apps/desktop, apps/web and crates/goat2-host together.
// Keys and presses that come from the system, as those of a person do, to the window in front. On Linux xdotool sends them
// (an X server and a window manager have to run), on macOS realInput.swift, which needs the Accessibility permission.
import { type ChildProcess, execFile, execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";

const running = new Set<ChildProcess>();
async function run(program: string, args: string[]) {
  const input = promisify(execFile)(program, args, { windowsHide: true }), { child } = input;
  running.add(child);
  try {
    await input;
  } catch (error) {
    if (running.has(child)) throw error;
  } finally {
    running.delete(child);
  }
}
/** After a case that failed while the person still typed. The keys would go to the next one. */
export function stopInput() {
  for (const child of running) {
    running.delete(child);
    child.kill();
  }
}
const onMac = process.platform === "darwin";
let built: string | undefined;
function macInput() {
  if (!built) {
    const folder = mkdtempSync(join(tmpdir(), "goat-real-input-")), program = join(folder, "input");
    process.once("exit", () => rmSync(folder, { recursive: true, force: true }));
    execFileSync("swiftc", [join(import.meta.dirname, "realInput.swift"), "-o", program], { windowsHide: true });
    built = program;
  }
  return built;
}

/** In the coordinates of the screen. */
export async function clickAt(x: number, y: number) {
  const at = [String(Math.round(x)), String(Math.round(y))];
  await (onMac ? run(macInput(), ["click", ...at]) : run("xdotool", ["mousemove", ...at, "click", "1"]));
}
/** One of Playwright's names, such as ControlOrMeta+a, Shift+Tab or Escape. */
export async function pressKey(name: string) {
  const parts = name.split("+");
  await (onMac ? run(macInput(), ["key", ...parts]) : run("xdotool", ["key", parts.map((part) => ({ ControlOrMeta: "ctrl", Shift: "shift", "/": "slash", "=": "equal", Enter: "Return" })[part] ?? part).join("+")]));
}
export async function typeText(text: string, delayMs: number) {
  await (onMac ? run(macInput(), ["type", String(delayMs), text]) : run("xdotool", ["type", "--delay", String(delayMs), text]));
}
