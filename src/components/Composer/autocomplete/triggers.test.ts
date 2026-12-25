import { describe, expect, it } from "vitest";
import { escapeToken, triggerQueryAt, triggerTokenEnd, unescapeToken } from "./triggers";

const FOLDER = "~/Downloads/V2 prototype · press play-html/";

describe("escapeToken", () => {
  it("round-trips a path with spaces, trigger chars and a backslash", () => {
    for (const path of [
      FOLDER,
      "~/a/node_modules/@types/",
      "/Volumes/#1 disk/a\\b",
      "~/two\nlines\ttabbed/",
      "~/plain",
    ]) {
      const token = escapeToken(path);
      expect(token).not.toMatch(/(^|[^\\])(\\\\)*[\s@#]/);
      expect(unescapeToken(token)).toBe(path);
    }
    expect(escapeToken("~/plain")).toBe("~/plain");
  });
});

describe("triggerQueryAt", () => {
  it("reads a plain token up to the caret", () => {
    expect(triggerQueryAt("see @src/ma", 11, "@")).toEqual({ query: "src/ma", start: 4 });
    expect(triggerQueryAt("see @src/main.rs now", 20, "@")).toBeNull();
    expect(triggerQueryAt("me@x", 4, "@")).toBeNull();
  });

  it("keeps an escaped space inside the token", () => {
    const text = `open @${escapeToken(FOLDER)}`;
    const found = triggerQueryAt(text, text.length, "@");
    expect(found?.start).toBe(5);
    expect(unescapeToken(found?.query ?? "")).toBe(FOLDER);
  });

  it("keeps an escaped line break inside the token", () => {
    const path = "~/two\nlines/";
    const text = `open @${escapeToken(path)}`;
    const found = triggerQueryAt(text, text.length, "@");
    expect(found?.start).toBe(5);
    expect(unescapeToken(found?.query ?? "")).toBe(path);
    expect(triggerTokenEnd(`${text} more`, 7)).toBe(text.length);
  });

  it("stays open on a backslash typed last", () => {
    expect(triggerQueryAt("@~/My\\", 6, "@")).toEqual({ query: "~/My\\", start: 0 });
  });

  it("ends at an unescaped space", () => {
    expect(triggerQueryAt("@~/My Folder", 12, "@")).toBeNull();
  });
});

describe("triggerTokenEnd", () => {
  it("stops at whitespace or a trigger char", () => {
    expect(triggerTokenEnd("@src/a.rs next", 3)).toBe(9);
    expect(triggerTokenEnd("@a#12", 1)).toBe(2);
  });

  it("runs through escaped characters, from anywhere in the token", () => {
    const text = `@${escapeToken(FOLDER)} and more`;
    const end = 1 + escapeToken(FOLDER).length;
    expect(triggerTokenEnd(text, 3)).toBe(end);
    // The caret between a backslash and the space it escapes.
    expect(triggerTokenEnd(text, text.indexOf("\\ ") + 1)).toBe(end);
  });
});
