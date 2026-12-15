// @vitest-environment happy-dom
import { renderHook } from "@testing-library/react";
import type { ReactNode } from "react";
import { describe, expect, it } from "vitest";
import { RevealQuery, useRevealed, useRevealedProse } from "./Disclosure";
import type { ViewItem } from "./pair";

const items: ViewItem[] = [
  { kind: "agent_message", text: "Checking the UI" },
  {
    kind: "tool_pair",
    call: { kind: "tool_call", id: "t1", name: "Read", input: { file_path: "/ui/app.ts" } },
    result: null,
  },
];

const under = (query: string) => ({
  wrapper: ({ children }: { children: ReactNode }) => (
    <RevealQuery.Provider value={query}>{children}</RevealQuery.Provider>
  ),
});

describe("find-in-conversation reveal", () => {
  // Prose reads on the page when nothing folds it, so a fold opens for a query
  // of any length that matches it; tool calls keep the three-letter floor.
  it("opens for a short query that matches what the agent said", () => {
    expect(renderHook(() => useRevealedProse(items), under("ui")).result.current).toBe(true);
    expect(renderHook(() => useRevealed(items), under("ui")).result.current).toBe(false);
  });

  it("does not open for a short query that only matches a tool call", () => {
    expect(renderHook(() => useRevealedProse(items), under("ts")).result.current).toBe(false);
  });

  it("stays shut with no query", () => {
    expect(renderHook(() => useRevealedProse(items), under("")).result.current).toBe(false);
  });
});
