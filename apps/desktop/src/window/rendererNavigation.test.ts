import { assert, it } from "@effect/vitest";
import { isSameOriginRendererNavigation } from "./rendererNavigation.ts";

it("rejects renderer navigations whose origin only serializes as null", () => {
  for (const applicationUrl of ["goat://app/", "goat-dev://app/"]) {
    assert.isTrue(
      isSameOriginRendererNavigation({
        applicationUrl,
        navigationUrl: `${applicationUrl}threads?id=1#latest`,
      }),
      applicationUrl,
    );
  }
  for (const navigationUrl of [
    "goat://other/",
    "goat://app.example/",
    "goat://app:8080/",
    "goat://user@other/",
    "goat:app",
    "goat-dev://app/",
    "file:///etc/passwd",
    "data:text/html,<p>hi</p>",
    "javascript:alert(1)",
    "about:blank",
    "blob:goat://app/0b5e2c4a",
  ]) {
    assert.isFalse(
      isSameOriginRendererNavigation({
        applicationUrl: "goat://app/",
        navigationUrl,
      }),
      navigationUrl,
    );
  }
  assert.isFalse(
    isSameOriginRendererNavigation({
      applicationUrl: "data:text/html,app",
      navigationUrl: "data:text/html,other",
    }),
  );
});
