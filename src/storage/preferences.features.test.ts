import { describe, expect, it } from "vitest";
import { DEFAULT_FEATURES, parseFeatures } from "./preferences";

const parse = (blob: object) => parseFeatures(JSON.stringify(blob));

describe("parseFeatures · the Git tab folded into Code", () => {
  it("drops the retired git flag", () => {
    expect(parse({ code: true, git: true })).not.toHaveProperty("git");
  });

  it("keeps the Code panel when either tab was on", () => {
    expect(parse({ code: false, git: true }).code).toBe(true);
    expect(parse({ code: true, git: false }).code).toBe(true);
    expect(parse({ git: true }).code).toBe(true);
  });

  it("leaves the panel off when both tabs were off", () => {
    expect(parse({ code: false, git: false }).code).toBe(false);
  });

  it("reads a blob saved since the merge as it is", () => {
    expect(parse({ code: false }).code).toBe(false);
    expect(parse({}).code).toBe(DEFAULT_FEATURES.code);
  });
});

describe("parseFeatures · Run became Preview", () => {
  it("is on by default, and for a layout saved while the Run tab defaulted off", () => {
    expect(DEFAULT_FEATURES.preview).toBe(true);
    expect(parse({ code: true, run: false }).preview).toBe(true);
    expect(parse({ code: true, run: true }).preview).toBe(true);
  });

  it("drops the retired run flag, and keeps a choice made about Preview itself", () => {
    expect(parse({ run: false })).not.toHaveProperty("run");
    expect(parse({ preview: false }).preview).toBe(false);
  });
});
