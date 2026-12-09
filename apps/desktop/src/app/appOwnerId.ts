import { randomUUID } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { app } from "electron";

/** userData/host-owner-id, made once per data dir's app settings (letters, digits and dashes). */
export function appOwnerId(): string {
  const file = join(app.getPath("userData"), "host-owner-id");
  try {
    const id = readFileSync(file, "utf8").trim();
    if (/^[A-Za-z0-9_-]{1,64}$/u.test(id)) return id;
  } catch {
    // First run: made below.
  }
  const id = randomUUID();
  mkdirSync(dirname(file), { recursive: true });
  writeFileSync(file, `${id}\n`, { mode: 0o600 });
  return id;
}
