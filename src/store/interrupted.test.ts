// What an agent's turn tells its user, and how often.

import { describe, expect, it } from "vitest";
import { shouldTell, type Told } from "./interrupted";

describe("shouldTell", () => {
  it("tells one failure once, however many ways it reports itself", () => {
    const told = new Map<string, Told>();
    expect(shouldTell(told, "a1", "failure")).toBe(true);
    expect(shouldTell(told, "a1", "failure")).toBe(false);
    expect(shouldTell(told, "a2", "failure")).toBe(true);
  });

  // A login the API refused: the provider's result ends the turn as failed,
  // the agent rests, and only then does the host say a sign-in is owed.
  it("still asks for the sign-in after the turn that needed it was told as failed", () => {
    const told = new Map<string, Told>();
    expect(shouldTell(told, "a1", "failure")).toBe(true);
    expect(shouldTell(told, "a1", "sign-in")).toBe(true);
    expect(shouldTell(told, "a1", "sign-in")).toBe(false);
  });

  it("adds no failure once the sign-in was asked for", () => {
    const told = new Map<string, Told>();
    expect(shouldTell(told, "a1", "sign-in")).toBe(true);
    expect(shouldTell(told, "a1", "failure")).toBe(false);
  });

  it("starts over with the next turn or spawn attempt", () => {
    const told = new Map<string, Told>();
    shouldTell(told, "a1", "sign-in");
    told.delete("a1");
    expect(shouldTell(told, "a1", "sign-in")).toBe(true);
  });
});
