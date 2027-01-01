import { describe, expect, it } from "vitest";
import type { CustomAgent } from "@/storage/customAgents";
import type { EnvironmentEntry } from "./environments";
import { GATES } from "./gates";
import { reviewerOn, reviewStartError } from "./review";

const local: EnvironmentEntry = {
  id: "local",
  name: "This Mac",
  kind: "local",
  connection: "connected",
};

const host = (features: string[]): EnvironmentEntry => ({
  id: "studio",
  name: "Studio",
  kind: "remote",
  connection: "connected",
  protocol: { version: 2, ops: ["review_start"], events: [], features },
});

const reviewer = { id: "ca-1", name: "Reviewer" } as CustomAgent;

describe("reviewerOn", () => {
  it("names This Mac's reviewer on This Mac only", () => {
    expect(reviewerOn("local", [reviewer], "")).toBe(reviewer);
    expect(reviewerOn("local", [], "")).toBeNull();
    // A paired host resolves its own, whatever this Mac has or has picked.
    expect(reviewerOn("studio", [reviewer], "")).toBeNull();
    expect(reviewerOn("studio", [reviewer], "ca-1")).toBeNull();
  });
});

describe("reviewStartError", () => {
  const refusal = new Error("No reviewer is set up — pick one in Settings › Review");

  it("sends a host from before the built-in reviewer to the host, not to this Mac's Settings", () => {
    const said = reviewStartError(host([]), refusal);
    expect(said).toBe(`Couldn't start the review: ${GATES.reviewBuiltIn.reason}`);
    expect(said).not.toContain("Settings › Review");
  });

  it("passes every other failure through as the host said it", () => {
    expect(reviewStartError(host([]), new Error("a review is already running"))).toBe(
      "Couldn't start the review: Error: a review is already running",
    );
    expect(reviewStartError(host(["review_built_in"]), "couldn't read the change: locked")).toBe(
      "Couldn't start the review: couldn't read the change: locked",
    );
    expect(reviewStartError(local, "the reviewer could not start: no such provider")).toBe(
      "Couldn't start the review: the reviewer could not start: no such provider",
    );
  });
});
