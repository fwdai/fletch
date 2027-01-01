import { describe, expect, it } from "vitest";
import { REVIEWER_PRESET } from "./presets";

describe("the Reviewer preset", () => {
  it("is seeded with the host's built-in brief, whole and trimmed", () => {
    const brief = REVIEWER_PRESET.instructions;
    expect(brief.startsWith("You are a rigorous code reviewer.")).toBe(true);
    expect(brief.endsWith("so review feedback never stops the run.")).toBe(true);
  });
});
