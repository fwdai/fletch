import { describe, expect, it } from "vitest";
import { type WorkInput, workState } from "./workState";

const at = (over: Partial<WorkInput>): WorkInput => ({
  busy: false,
  asking: false,
  failed: false,
  unseen: false,
  building: false,
  pr: null,
  ...over,
});

describe("workState", () => {
  it("is working mid-turn", () => {
    expect(workState(at({ busy: true }))).toBe("working");
  });

  it("needs the user when it asks, even though the turn is still open", () => {
    expect(workState(at({ busy: true, asking: true }))).toBe("needs-you");
  });

  it("needs the user when it failed, whatever it had opened", () => {
    expect(workState(at({ failed: true, pr: "open" }))).toBe("needs-you");
  });

  it("is ready to check with an open pull request, read or not", () => {
    expect(workState(at({ pr: "open" }))).toBe("ready");
    expect(workState(at({ pr: "open", unseen: true }))).toBe("ready");
  });

  it("goes back to working when a turn starts on an open pull request", () => {
    expect(workState(at({ pr: "open", busy: true }))).toBe("working");
  });

  it("is shipped once the pull request merged", () => {
    expect(workState(at({ pr: "merged" }))).toBe("shipped");
  });

  it("needs the user after a turn nobody has read", () => {
    expect(workState(at({ unseen: true }))).toBe("needs-you");
  });

  it("needs the user when the queue's build ended a turn without a pull request", () => {
    expect(workState(at({ building: true }))).toBe("needs-you");
  });

  it("is idle when read with nothing open, or its pull request was closed", () => {
    expect(workState(at({}))).toBe("idle");
    expect(workState(at({ pr: "closed" }))).toBe("idle");
  });
});
