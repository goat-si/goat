import { recognizeRemoteWith } from "../__tests__/recognize.ts";
import { expect, it } from "vitest";
import { definition } from "./definition.ts";

it.each([
  "git@ssh.bitbucket.org:workspace/repo.git",
  "ssh://git@altssh.bitbucket.org:443/workspace/repo.git",
])("identifies Cloud SSH remote %s", (url) => {
  expect(recognizeRemoteWith(definition, url)).toEqual({
    kind: "bitbucket",
    name: "Bitbucket",
    baseUrl: "https://bitbucket.org",
  });
});
