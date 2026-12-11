import { compareHostVersion } from "./compareHostVersion.ts";

export function olderHostWarning(host: string, app: string, owner: string | null): boolean {
  const order = compareHostVersion(host, app);
  return owner === "service" && order !== undefined && order < 0;
}
