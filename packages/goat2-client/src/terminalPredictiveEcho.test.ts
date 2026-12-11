import { describe, expect, it } from "vitest";
import {
  MAX_PENDING_PREDICTIONS,
  PREDICTION_MIN_DEADLINE_MS,
  TerminalPredictiveEcho,
  TRUST_IDLE_MS,
} from "./terminalPredictiveEcho.ts";

/** Types `text` one key at a time at `now`, then echoes each key back `rtt` ms later. */
function typeAndEcho(echo: TerminalPredictiveEcho, text: string, now: number, rtt: number): number {
  for (const char of text) {
    echo.noteInput(char, now);
    echo.noteOutput(char, now + rtt);
    now += rtt + 1;
  }
  return now;
}

describe("TerminalPredictiveEcho (Perf-R6c)", () => {
  it("never predicts while the echo is fast, such as a terminal on this machine", () => {
    const echo = new TerminalPredictiveEcho();
    let now = typeAndEcho(echo, "ls -la", 0, 5);
    expect(echo.roundTripMs).toBeLessThan(10);
    echo.noteInput("x", now);
    expect(echo.active).toBe(false);
    expect(echo.predicted).toBe("");
    now += 5;
    echo.noteOutput("x", now);
  });

  it("turns on above the high round trip and off only below the low one (hysteresis)", () => {
    const echo = new TerminalPredictiveEcho();
    let now = typeAndEcho(echo, "abc", 0, 150);
    expect(echo.active).toBe(true);
    // 45 ms is between the bounds: still on.
    now = typeAndEcho(echo, "abcdefghijklmnopqrst", now, 45);
    expect(echo.roundTripMs).toBeGreaterThan(30);
    expect(echo.roundTripMs).toBeLessThan(60);
    expect(echo.active).toBe(true);
    now = typeAndEcho(echo, "abcdefghijklmnopqrst", now, 5);
    expect(echo.active).toBe(false);
    // Back between the bounds from below: stays off.
    typeAndEcho(echo, "abcdefghij", now, 45);
    expect(echo.active).toBe(false);
  });

  it("draws typed characters only once the epoch's first keystroke was echoed", () => {
    const echo = new TerminalPredictiveEcho();
    let now = typeAndEcho(echo, "abc", 0, 150);
    echo.noteInput("\r", now);
    // A fresh epoch: the shell prints its prompt, then nothing is drawn until the host echoes a key typed after it.
    echo.noteOutput("\r\n$ ", now + 100);
    echo.noteInput("g", now + 101);
    echo.noteInput("i", now + 102);
    expect(echo.predicted).toBe("");
    echo.noteOutput("g", now + 250);
    expect(echo.predicted).toBe("i");
    echo.noteInput("t", now + 260);
    expect(echo.predicted).toBe("it");
    echo.noteOutput("\x1b[32mi\x1b[0mt", now + 400);
    expect(echo.predicted).toBe("");
    now += 400;
    expect(echo.deadline).toBeNull();
  });

  it("never draws what a prompt that does not echo receives (a password)", () => {
    const echo = new TerminalPredictiveEcho();
    let now = typeAndEcho(echo, "sudo ls", 0, 150);
    echo.noteInput("\r", now);
    echo.noteOutput("\r\nPassword: ", now + 150);
    for (const char of "hunter2") {
      now += 50;
      echo.noteInput(char, now);
      expect(echo.predicted).toBe("");
    }
    expect(echo.expire(now + PREDICTION_MIN_DEADLINE_MS)).toBe(true);
    expect(echo.predicted).toBe("");
  });

  it("drops predictions and trust on output that does not echo them, and on overdue echoes", () => {
    const echo = new TerminalPredictiveEcho();
    const now = typeAndEcho(echo, "abc", 0, 150);
    echo.noteInput("x", now);
    echo.noteInput("y", now + 1);
    expect(echo.predicted).toBe("xy");
    echo.noteOutput("\r\nother program output\r\n", now + 10);
    expect(echo.predicted).toBe("");
    echo.noteInput("z", now + 20);
    expect(echo.predicted).toBe("");
    echo.noteOutput("z", now + 170);
    echo.noteInput("w", now + 180);
    expect(echo.predicted).toBe("w");
    expect(echo.deadline).toBe(now + 180 + PREDICTION_MIN_DEADLINE_MS);
    expect(echo.expire(now + 181)).toBe(false);
    expect(echo.expire(now + 180 + PREDICTION_MIN_DEADLINE_MS)).toBe(true);
    expect(echo.predicted).toBe("");
  });

  it.each([
    ["Enter", "\r"],
    ["Backspace", "\x7f"],
    ["an arrow key", "\x1b[A"],
    ["a paste", "echo hi"],
    ["an IME commit", "한"],
    ["a focus report", "\x1b[I"],
  ])("ends the epoch on %s", (_name, data) => {
    const echo = new TerminalPredictiveEcho();
    const now = typeAndEcho(echo, "abc", 0, 150);
    echo.noteInput("x", now);
    expect(echo.predicted).toBe("x");
    echo.noteInput(data, now + 1);
    expect(echo.predicted).toBe("");
    echo.noteInput("y", now + 2);
    expect(echo.predicted).toBe("");
  });

  it("stops predicting past the pending limit", () => {
    const echo = new TerminalPredictiveEcho();
    const now = typeAndEcho(echo, "abc", 0, 150);
    for (let index = 0; index < MAX_PENDING_PREDICTIONS; index += 1) echo.noteInput("a", now);
    expect(echo.predicted).toHaveLength(MAX_PENDING_PREDICTIONS);
    echo.noteInput("a", now);
    expect(echo.predicted).toBe("");
  });
});

describe("TerminalPredictiveEcho trust (Perf-R6c review)", () => {
  it("never trusts output that only contains a typed key, such as a prompt that arrives after keys were typed ahead", () => {
    const echo = new TerminalPredictiveEcho();
    const now = typeAndEcho(echo, "sudo ls", 0, 150);
    echo.noteInput("\r", now);
    // The person types the password before the prompt shows; the prompt holds the same characters.
    echo.noteInput("P", now + 10);
    echo.noteInput("a", now + 20);
    echo.noteOutput("\r\n[sudo] Password for a: ", now + 150);
    expect(echo.predicted).toBe("");
    for (const char of "ss") {
      echo.noteInput(char, now + 200);
      expect(echo.predicted).toBe("");
    }
    echo.noteOutput("a and more", now + 300);
    expect(echo.predicted).toBe("");
  });

  it("confirms only an echo that is exactly the next typed keys", () => {
    const echo = new TerminalPredictiveEcho();
    const now = typeAndEcho(echo, "abc", 0, 150);
    echo.noteInput("x", now);
    echo.noteInput("y", now + 1);
    // Cursor moves and colors alone neither confirm nor drop.
    echo.noteOutput("\x1b[K\x1b[0m", now + 2);
    expect(echo.predicted).toBe("xy");
    echo.noteOutput("x", now + 150);
    expect(echo.predicted).toBe("y");
    // A line editor that redraws the whole line prints more than the next key: predictions stop.
    echo.noteOutput("\rabcxy", now + 160);
    expect(echo.predicted).toBe("");
  });
});

describe("TerminalPredictiveEcho trust after review round 2 (Perf-R6c)", () => {
  it("never trusts a key typed ahead of the prompt, even when the prompt arrives split so its first chunk matches", () => {
    const echo = new TerminalPredictiveEcho();
    const now = typeAndEcho(echo, "xyz", 0, 150);
    echo.noteInput("\r", now);
    echo.noteInput("P", now + 10);
    echo.noteOutput("\r\nP", now + 150);
    echo.noteOutput("assword: ", now + 160);
    for (const char of "ass") {
      echo.noteInput(char, now + 200);
      expect(echo.predicted).toBe("");
    }
  });

  it("drops trust on printed text that echoes nothing, even with nothing pending", () => {
    const echo = new TerminalPredictiveEcho();
    const now = typeAndEcho(echo, "abc", 0, 150);
    echo.noteInput("x", now);
    expect(echo.predicted).toBe("x");
    echo.noteOutput("x", now + 150);
    echo.noteOutput("Password: ", now + 160);
    echo.noteInput("s", now + 170);
    expect(echo.predicted).toBe("");
  });

  it("lets trust lapse a second after the last confirmed echo", () => {
    const echo = new TerminalPredictiveEcho();
    const now = typeAndEcho(echo, "abc", 0, 150);
    echo.noteInput("x", now + TRUST_IDLE_MS + 1);
    expect(echo.predicted).toBe("");
    echo.noteOutput("x", now + TRUST_IDLE_MS + 150);
    echo.noteInput("y", now + TRUST_IDLE_MS + 160);
    expect(echo.predicted).toBe("y");
  });
});
