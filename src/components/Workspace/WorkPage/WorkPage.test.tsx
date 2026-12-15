// @vitest-environment happy-dom
// A workspace opens on its work: the state in the header, what was asked, the
// stage and the one thing to do now — the question itself when the agent is
// waiting, what it is doing while it works — what it concluded, and a line
// for each thing behind it; the conversation opens in place, ⌘F included.

import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: () => Promise.resolve(undefined) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));
const { composer } = vi.hoisted(() => ({
  composer: vi.fn((_props: { placeholder?: string }) => null),
}));
vi.mock("@/components/Composer", () => ({ Composer: composer }));
vi.mock("@/components/Composer/EnvironmentFrame", () => ({
  EnvironmentFrame: ({ children }: { children: unknown }) => children,
}));
vi.mock("@/storage/projectSettings", () => ({ getLinearTeamId: () => Promise.resolve(undefined) }));

import type {
  AgentRecord,
  GitState,
  PrChecks,
  PrState,
  RoadmapItem,
  Workspace as Snapshot,
} from "@/api";
import { type ChatItem, useAppStore } from "@/store";
import { act, fireEvent, render, screen } from "@/test/render";
import { Workspace } from "..";
import { WorkPage } from ".";

const agent = (over: Partial<AgentRecord> = {}) =>
  ({
    id: "fuji",
    project_id: "p1",
    name: "fuji",
    provider: "claude",
    repos: [{ repo_path: "/w/fletch", subdir: "", branch: "feat/fuji" }],
    task: "Make the login page remember me",
    title: "Remember me",
    status: "idle",
    created_at: new Date().toISOString(),
    ...over,
  }) as AgentRecord;

const ticket = {
  id: "i1",
  project_id: "p1",
  code: "FLT-11",
  title: "Portal sync for existing subscribers",
  why: "Subscribers who hit Upgrade should land in the billing portal.",
  status: "in_review",
  accept: ["Subscribers skip checkout", "The legacy handler is removed"],
  agent_id: "fuji",
  created_at: 0,
} as unknown as RoadmapItem;

const git = (over: Partial<GitState> = {}): GitState => ({
  branch: "feat/fuji",
  parent_branch: "main",
  ahead: 0,
  behind: 0,
  unpushed: 0,
  files: [],
  additions: 0,
  deletions: 0,
  has_origin: true,
  ...over,
});
const openPr = { number: 41, url: "https://x/41", state: "open", title: "t" } as PrState;
const passing: PrChecks = {
  merge_state: "clean",
  rollup: "passing",
  total: 3,
  passed: 3,
  failed: 0,
  pending: 0,
  required_failing: [],
  runs: [],
};

const user = (text: string): ChatItem => ({ kind: "user_message", text });
const say = (text: string): ChatItem => ({ kind: "agent_message", text });
const call = (id: string, name: string, input: unknown): ChatItem =>
  ({ kind: "tool_call", id, name, input }) as ChatItem;
const result = (id: string): ChatItem =>
  ({ kind: "tool_result", tool_use_id: id, content: "ok", is_error: false }) as ChatItem;

function seat(a: AgentRecord, log: ChatItem[]) {
  useAppStore.setState({
    workspace: {
      repos: ["/w/fletch"],
      projects: [{ path: "/w/fletch", name: "fletch", project_id: "p1", label: null }],
      agents: [a],
    } as unknown as Snapshot,
    selectedAgentId: a.id,
    managedLogs: { [a.id]: log },
    github: { authenticated: true } as never,
  });
}

const state = () => document.querySelector(".work-state")?.textContent;
const decision = () => document.querySelector(".wp-decision");
const door = (name: string) =>
  [...document.querySelectorAll(".wp-door-line")].find(
    (d) => d.querySelector(".wp-door-name")?.textContent === name,
  );

beforeEach(() => {
  composer.mockClear();
  useAppStore.setState(useAppStore.getInitialState(), true);
});

describe("WorkPage", () => {
  it("reads as ready to check: the item, the review stage, its next step, and the doors", () => {
    const fuji = agent();
    seat(fuji, [
      user("Build FLT-11"),
      call("t1", "Read", { file_path: "/a.ts" }),
      result("t1"),
      say("Subscribers now skip checkout."),
    ]);
    useAppStore.setState({
      gitStates: { fuji: git({ ahead: 2 }) },
      prStates: { fuji: openPr },
      prChecks: { fuji: passing },
      prComments: { fuji: { unresolved: [] } },
      rightCollapsed: true,
    });
    render(<WorkPage agent={fuji} item={ticket} banners={null} />);

    expect(state()).toBe("Ready to check");
    expect(document.querySelector(".wp-h1")?.textContent).toBe(ticket.title);
    expect(document.querySelector(".wp-why")?.textContent).toBe(ticket.why);
    // The header names the item by its code; the page says its title.
    expect(document.querySelector(".center-h .rm-chip")?.textContent).toBe("FLT-11");

    expect(decision()?.querySelector(".wp-stage.cur")?.textContent).toBe("Review");
    expect(decision()?.querySelectorAll(".wp-stage.done")).toHaveLength(3);
    expect(decision()?.querySelector(".wp-say")?.textContent).toBe(
      "Pull request · #41 · ready to merge",
    );
    expect(screen.getByText("Subscribers now skip checkout.")).not.toBeNull();

    expect(door("Acceptance")?.textContent).toContain("2 criteria");
    expect(door("Changes")?.textContent).toContain("2 ahead of main · pushed");
    expect(door("Checks")?.textContent).toContain("3 passed");
    expect(door("Conversation")?.textContent).toContain("1 turn");

    // The one action is the Git footer's merge; it opens the Git tab.
    fireEvent.click(screen.getByRole("button", { name: "Merge PR…" }));
    expect(useAppStore.getState().rightPanelTabs.fuji).toBe("git");
    expect(useAppStore.getState().rightCollapsed).toBe(false);

    // The acceptance criteria open in place.
    expect(document.querySelector(".rm-accept")).toBeNull();
    fireEvent.click(door("Acceptance") as Element);
    expect([...document.querySelectorAll(".rm-accept li")].map((li) => li.textContent)).toEqual(
      ticket.accept,
    );

    expect(composer.mock.lastCall?.[0].placeholder).toBe("Ask for a change…");
  });

  it("puts the question the agent is waiting on in the card, answerable there", () => {
    const fuji = agent({ status: "running" });
    seat(fuji, [
      user("Trial users and the portal"),
      call("q1", "AskUserQuestion", {
        questions: [
          {
            question: "Portal, or checkout with the trial carried over?",
            options: [{ label: "Checkout" }, { label: "Portal" }],
          },
        ],
      }),
    ]);
    const answerToolUse = vi.fn(() => Promise.resolve());
    useAppStore.setState({ pendingToolUse: { fuji: { q1: "req-1" } }, answerToolUse });
    render(<WorkPage agent={fuji} item={null} banners={null} />);

    expect(state()).toBe("Needs you");
    const card = decision() as Element;
    expect(card.textContent).toContain("Portal, or checkout with the trial carried over?");
    fireEvent.click(
      [...card.querySelectorAll(".q-opt")].find((b) =>
        b.textContent?.includes("Checkout"),
      ) as Element,
    );
    expect(answerToolUse).toHaveBeenCalledWith("fuji", "q1", expect.anything(), "allow", undefined);
  });

  it("shows what a running turn is doing, with Stop, and no outcome before it ends", () => {
    const fuji = agent({ status: "running" });
    seat(fuji, [
      user("Virtualize the list"),
      call("b1", "Bash", { command: "pnpm test invoices" }),
    ]);
    const stop = vi.fn(() => Promise.resolve());
    useAppStore.setState({ stop });
    render(<WorkPage agent={fuji} item={null} banners={null} />);

    expect(state()).toBe("Working");
    expect(document.querySelector(".wp-live .steprun-live")?.textContent).toContain(
      "pnpm test invoices",
    );
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    expect(stop).toHaveBeenCalledWith("fuji");
    expect(document.querySelector(".wp-outcome")).toBeNull();
    expect(door("Conversation")?.textContent).toContain("live");
    expect(composer.mock.lastCall?.[0].placeholder).toBe("Steer it, or queue a follow-up…");
  });

  it("opens the conversation in place, and ⌘F opens it with the find bar", () => {
    const fuji = agent();
    seat(fuji, [user("Make the login page remember me"), say("Done.")]);
    const { unmount } = render(<WorkPage agent={fuji} item={null} banners={null} />);

    expect(document.querySelector(".wp-talk")).toBeNull();
    fireEvent.click(door("Conversation") as Element);
    expect(document.querySelector(".wp-talk .m-user")?.textContent).toContain(
      "Make the login page remember me",
    );
    fireEvent.click(door("Conversation") as Element);
    expect(document.querySelector(".wp-talk")).toBeNull();
    unmount();

    render(<WorkPage agent={fuji} item={null} banners={null} />);
    // Either platform's chord: ⌘ is Mod on a Mac, Ctrl elsewhere.
    fireEvent.keyDown(document.body, { key: "f", metaKey: true, ctrlKey: true });
    expect(document.querySelector(".wp-talk")).not.toBeNull();
    expect(document.getElementById("chat-search-input")).not.toBeNull();
  });

  it("opens the conversation for a request to show one of its rows", () => {
    const fuji = agent();
    seat(fuji, [user("Make the login page remember me"), say("Done.")]);
    render(<WorkPage agent={fuji} item={null} banners={null} />);
    expect(document.querySelector(".wp-talk")).toBeNull();

    // Another conversation's request is not this page's.
    act(() => useAppStore.setState({ chatFocus: { agentId: "etna", toolUseId: "t1" } }));
    expect(document.querySelector(".wp-talk")).toBeNull();

    // Stepping back out of a sub-agent thread asks for its card here.
    act(() => useAppStore.setState({ chatFocus: { agentId: "fuji", toolUseId: "t1" } }));
    expect(document.querySelector(".wp-talk")).not.toBeNull();
  });

  it("is how a sidebar workspace opens while the preference is on; a hidden chat opens as a chat", () => {
    const fuji = agent();
    seat(fuji, [user("Make the login page remember me"), say("Done.")]);
    const { unmount } = render(<Workspace />);
    expect(document.querySelector(".work-page")).not.toBeNull();
    unmount();

    useAppStore.setState({ features: { ...useAppStore.getState().features, workPage: false } });
    const off = render(<Workspace />);
    expect(document.querySelector(".work-page")).toBeNull();
    expect(document.querySelector(".chat .m-user")?.textContent).toContain("remember me");
    off.unmount();

    // The local reviewer's chat: registered off the sidebar.
    const reviewer = agent({ id: "rev" });
    useAppStore.setState({
      features: { ...useAppStore.getState().features, workPage: true },
      offSidebarAgents: { rev: reviewer },
      selectedAgentId: "rev",
      managedLogs: { rev: [user("Review the diff")] },
    });
    render(<Workspace />);
    expect(document.querySelector(".work-page")).toBeNull();
    expect(document.querySelector(".chat .m-user")?.textContent).toContain("Review the diff");
  });
});
