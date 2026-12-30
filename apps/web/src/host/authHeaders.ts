export function authHeaders(
  token: string,
  jsonBody = false,
  emptyToken: "omit" | "include" = "omit",
): Record<string, string> {
  const headers: Record<string, string> = {};
  if (token.length > 0 || emptyToken === "include") headers.Authorization = `Bearer ${token}`;
  if (jsonBody) headers["Content-Type"] = "application/json";
  return headers;
}
