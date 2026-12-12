// @vitest-environment jsdom
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { SlackScopeNotice } from "./SlackScopeNotice.tsx";

describe("SlackScopeNotice", () => {
  it("shows unknown when the report or granted scopes are absent", () => {
    expect(renderToStaticMarkup(<SlackScopeNotice />)).toContain("not checked yet");
    expect(renderToStaticMarkup(<SlackScopeNotice report={{ missingRequired: [], missingFeature: [] }} />)).toContain("not checked yet");
  });
  it("warns when required scopes are missing", () => {
    const html = renderToStaticMarkup(<SlackScopeNotice report={{ granted: [], missingRequired: ["chat:write"], missingFeature: [] }} />);
    expect(html).toContain('role="alert"');
    expect(html).toContain("chat:write");
    expect(html).toContain("cannot answer");
  });
  it("lists missing features and a repair disclosure", () => {
    const html = renderToStaticMarkup(<SlackScopeNotice report={{ granted: [], missingRequired: [], missingFeature: ["users:read", "im:write"] }} />);
    expect(html).toContain("people lookup");
    expect(html).toContain("direct messages");
    expect(html).toContain("reinstall");
  });
  it("shows complete only after a scope check", () => {
    expect(renderToStaticMarkup(<SlackScopeNotice report={{ granted: [], missingRequired: [], missingFeature: [] }} />)).toContain("All permissions present");
  });
});
