import { describe, expect, it } from "vitest";
import type { AgentRecord } from "@/api";
import type { WorkState } from "@/workState";
import { orderByWork } from "./workOrder";

const agent = (id: string) => ({ id }) as AgentRecord;

/** Rows newest first, as the group lists them, each with its state. */
function rows(spec: [string, WorkState][]) {
  return { agents: spec.map(([id]) => agent(id)), states: spec.map(([, s]) => s) };
}

const ids = (list: AgentRecord[]) => list.map((a) => a.id);
const shape = ({ front, rest }: ReturnType<typeof orderByWork>) => ({
  front: ids(front),
  rest: ids(rest),
});

describe("orderByWork", () => {
  it("leaves a group with nothing to act on in the list's order", () => {
    const { agents, states } = rows([
      ["a", "idle"],
      ["b", "shipped"],
      ["c", "idle"],
    ]);
    const { front, rest } = orderByWork(agents, states);
    expect(front).toEqual([]);
    expect(rest).toEqual(agents);
  });

  it("leads with needs-you, then ready, then working, each keeping the list's order", () => {
    const { agents, states } = rows([
      ["a", "ready"],
      ["b", "idle"],
      ["c", "working"],
      ["d", "needs-you"],
      ["e", "shipped"],
      ["f", "ready"],
      ["g", "needs-you"],
      ["h", "working"],
      ["i", "idle"],
    ]);
    expect(shape(orderByWork(agents, states))).toEqual({
      front: ["d", "g", "a", "f", "c", "h"],
      // Shipped and idle stay together, in the list's order.
      rest: ["b", "e", "i"],
    });
  });

  it("places the held row by the state it holds, not its own", () => {
    // `b` was shown as needing the user; selecting it marked its turn seen.
    const { agents, states } = rows([
      ["a", "needs-you"],
      ["b", "idle"],
      ["c", "needs-you"],
      ["d", "ready"],
    ]);
    expect(shape(orderByWork(agents, states, { agent: agents[1], state: "needs-you" }))).toEqual({
      front: ["a", "b", "c", "d"],
      rest: [],
    });
    // And a row held in the rest stays there while its own state moves on.
    expect(
      shape(
        orderByWork(agents, ["idle", "working", "idle", "idle"], {
          agent: agents[1],
          state: "idle",
        }),
      ),
    ).toEqual({ front: [], rest: ["a", "b", "c", "d"] });
  });

  it("tells two hosts' workspaces of one id apart", () => {
    // `fuji` on this Mac and `fuji` on a paired host: holding one leaves its
    // namesake where its own state puts it.
    const mine = agent("fuji");
    const theirs = agent("fuji");
    const { front, rest } = orderByWork([mine, theirs], ["idle", "idle"], {
      agent: theirs,
      state: "working",
    });
    expect(front).toHaveLength(1);
    expect(front[0]).toBe(theirs);
    expect(rest).toHaveLength(1);
    expect(rest[0]).toBe(mine);
  });
});
