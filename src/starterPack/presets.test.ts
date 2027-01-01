import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { REVIEWER_PRESET } from "./presets";

describe("the Reviewer preset", () => {
  it("carries the same brief as the host's built-in reviewer", () => {
    const hostBrief = readFileSync(
      new URL("../../crates/fletch-core/src/review/reviewer_brief.md", import.meta.url),
      "utf8",
    );
    expect(REVIEWER_PRESET.instructions).toBe(hostBrief.trim());
  });
});
