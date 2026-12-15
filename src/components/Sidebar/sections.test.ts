import { describe, expect, it } from "vitest";
import type { AgentRecord } from "@/api";
import type { WorkState } from "@/workState";
import { sectionAgents } from "./sections";

const agent = (id: string) => ({ id }) as AgentRecord;

/** Rows newest first, as the group lists them, each with its state. */
function rows(spec: [string, WorkState][]) {
  return { agents: spec.map(([id]) => agent(id)), states: spec.map(([, s]) => s) };
}

const ids = (list: AgentRecord[]) => list.map((a) => a.id);
const shape = ({ sections, rest }: ReturnType<typeof sectionAgents>) => ({
  sections: sections.map((s) => [s.state, ids(s.agents)]),
  rest: ids(rest),
});

describe("sectionAgents", () => {
  it("leaves a group with nothing to act on as one unlabelled list", () => {
    const { agents, states } = rows([
      ["a", "idle"],
      ["b", "shipped"],
      ["c", "idle"],
    ]);
    const { sections, rest } = sectionAgents(agents, states);
    expect(sections).toEqual([]);
    expect(rest).toEqual(agents);
  });

  it("lists needs-you, working and ready first, in that order, each keeping the list's order", () => {
    const { agents, states } = rows([
      ["a", "ready"],
      ["b", "idle"],
      ["c", "working"],
      ["d", "needs-you"],
      ["e", "shipped"],
      ["f", "ready"],
      ["g", "needs-you"],
      ["h", "idle"],
    ]);
    expect(shape(sectionAgents(agents, states))).toEqual({
      sections: [
        ["needs-you", ["d", "g"]],
        ["working", ["c"]],
        ["ready", ["a", "f"]],
      ],
      // Shipped and idle stay together, in the list's order.
      rest: ["b", "e", "h"],
    });
  });

  it("drops a section with no row in it", () => {
    const { agents, states } = rows([
      ["a", "idle"],
      ["b", "ready"],
    ]);
    expect(shape(sectionAgents(agents, states))).toEqual({
      sections: [["ready", ["b"]]],
      rest: ["a"],
    });
  });

  it("places the held row by the state it holds, not its own", () => {
    // `b` was shown as needing the user; selecting it marked its turn seen.
    const { agents, states } = rows([
      ["a", "needs-you"],
      ["b", "idle"],
      ["c", "needs-you"],
      ["d", "idle"],
    ]);
    expect(shape(sectionAgents(agents, states, { agent: agents[1], state: "needs-you" }))).toEqual({
      sections: [["needs-you", ["a", "b", "c"]]],
      rest: ["d"],
    });
    // And a row held in the rest stays there while its own state moves on.
    expect(
      shape(
        sectionAgents(agents, ["idle", "working", "idle", "idle"], {
          agent: agents[1],
          state: "idle",
        }),
      ),
    ).toEqual({ sections: [], rest: ["a", "b", "c", "d"] });
  });

  it("tells two hosts' workspaces of one id apart", () => {
    // `fuji` on this Mac and `fuji` on a paired host: holding one leaves its
    // namesake where its own state puts it.
    const mine = agent("fuji");
    const theirs = agent("fuji");
    const { sections, rest } = sectionAgents([mine, theirs], ["idle", "idle"], {
      agent: theirs,
      state: "working",
    });
    expect(sections).toHaveLength(1);
    expect(sections[0].agents).toHaveLength(1);
    expect(sections[0].agents[0]).toBe(theirs);
    expect(rest).toHaveLength(1);
    expect(rest[0]).toBe(mine);
  });
});
