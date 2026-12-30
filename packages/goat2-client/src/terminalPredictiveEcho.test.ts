import { describe, expect, it } from "vitest";
import {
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
