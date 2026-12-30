// The bug this pins: agent ids are landmark names, and the backend recycles the
// names of archived agents. Spawning a draft under a recycled name returned a
// record whose id the store ALREADY held — as the archived predecessor. The
// spawn path selected that id before the workspace refresh landed, so the chat
// mounted against the archived record (its provider/model/effort/custom agent),
// and since the id — and so the React key — never changed, the composer's
// mount-time picker state was never corrected until the user switched chats.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { create } from "zustand";

const { spawnAgent, sendUserMessage, getWorkspace } = vi.hoisted(() => ({
  spawnAgent: vi.fn(),
  sendUserMessage: vi.fn(),
  getWorkspace: vi.fn(),
}));
vi.mock("@/api", () => ({ api: { spawnAgent, sendUserMessage, getWorkspace } }));
vi.mock("@/storage/settings", () => ({ setSetting: vi.fn() }));
vi.mock("@/data/slashCommands", () => ({ discoverCommands: vi.fn() }));

import type { AgentRecord, Workspace } from "@/api";
import { workspaceTypesKey } from "@/components/Composer/workspaceType";
import { testEngine } from "@/test/engine";
import { adoptSpawnedAgent } from "./adoptSpawnedAgent";
import { createDraftsSlice } from "./drafts";
import { activeEnvironmentId, LOCAL_ENVIRONMENT_ID, setEnvironmentsSource } from "./environments";
import { BLANK_HOST_STATE } from "./hostState";
import type { AppState } from "./types";
import { createWorkspaceTypesSlice } from "./workspaceTypes";

const NAME = "chimborazo";

const record = (over: Partial<AgentRecord>): AgentRecord =>
  ({
    id: NAME,
    project_id: "p1",
    name: NAME,
    provider: "claude",
    repos: [{ repo_path: "/repos/app", subdir: "app" }],
    task: "",
    status: "idle",
    created_at: "2026-01-01T00:00:00Z",
    ...over,
  }) as AgentRecord;

/** The archived agent that used to own this name — a different provider, model
 *  and custom agent than the one about to be spawned. */
const archived = record({
  provider: "codex",
  model: "gpt-5-codex",
  custom_agent_id: "reviewer",
  effort: "high",
  archive: { archived_at: "2026-01-02T00:00:00Z", repos: [], diff_stats: {} as never },
});

const unrelated = record({ id: "eiger", name: "eiger" });

/** What the backend returns for the fresh spawn under the recycled name. */
const fresh = record({ provider: "claude", model: "claude-opus-5", status: "spawning" });

const workspaceWith = (agents: AgentRecord[]): Workspace => ({
  repos: ["/repos/app"],
  projects: [],
  agents,
});

const makeStore = (workspace: Workspace) => {
  const store = create<AppState>()(
    (set, get) =>
      ({
        ...createDraftsSlice(set, get, testEngine(activeEnvironmentId())),
        ...createWorkspaceTypesSlice(set, get, testEngine(activeEnvironmentId())),
      }) as AppState,
  );
  store.setState({
    // The per-agent maps a spawn clears for its agent's name.
    ...BLANK_HOST_STATE,
    workspace,
    drafts: [{ id: "d1", repoPath: "/repos/app", name: NAME, provider: "claude", base: "main" }],
    composerDrafts: {},
    editorDrafts: {},
    customAgents: [],
    modelsByAgent: {},
    skills: [],
    managedLogs: {},
    sending: {},
    // biome-ignore lint/suspicious/noExplicitAny: partial store seed
  } as any);
  return store;
};

describe("adoptSpawnedAgent", () => {
  it("replaces an archived record that still holds the recycled id", () => {
    const next = adoptSpawnedAgent(workspaceWith([unrelated, archived]), fresh);
    expect(next?.agents).toEqual([fresh, unrelated]);
  });

  it("adds the record when the snapshot has never seen the id", () => {
    const next = adoptSpawnedAgent(workspaceWith([unrelated]), fresh);
    expect(next?.agents).toEqual([fresh, unrelated]);
  });

  it("is a no-op before the workspace has loaded", () => {
    expect(adoptSpawnedAgent(null, fresh)).toBeNull();
  });
});

describe("spawning a draft under a recycled landmark name", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    spawnAgent.mockResolvedValue(fresh);
    sendUserMessage.mockResolvedValue(false);
    // The refresh yields nothing, so the store is exactly what the spawn path
    // itself committed — the window the chat mounts in before a snapshot lands.
    getWorkspace.mockResolvedValue(null);
  });

  it("selects the fresh record, not the archived one that shared its id", async () => {
    const store = makeStore(workspaceWith([unrelated, archived]));

    await store.getState().spawnFromDraft("d1", "ship it", "claude", "claude-opus-5");

    const { selectedAgentId, workspace } = store.getState();
    expect(selectedAgentId).toBe(NAME);
    const selected = workspace?.agents.find((a) => a.id === selectedAgentId);
    expect(selected).toEqual(fresh);
    // The prompt rides the spawn as the record's task, so the returned record
    // and every later snapshot carry it — no client-side seed to be clobbered
    // by a refresh while the process starts.
    expect(spawnAgent.mock.calls[0]?.at(-4)).toBe("ship it");
    // No account picked: the spawn follows the active one in Settings.
    expect(spawnAgent.mock.calls[0]?.at(-3)).toBeUndefined();
    // No folder chips: nothing granted.
    expect(spawnAgent.mock.calls[0]?.at(-2)).toEqual([]);
    // No answer from the host for the draft's inputs, so the chip declares
    // nothing and nothing is sent: Settings and the project's placement decide.
    expect(spawnAgent.mock.calls[0]?.at(-1)).toBeUndefined();
    // The archived predecessor is gone entirely — one record per id.
    expect(workspace?.agents.filter((a) => a.id === NAME)).toHaveLength(1);
    expect(workspace?.agents).toContainEqual(unrelated);
  });

  it("starts the new agent without what the name's last holder left behind", async () => {
    // A read still in flight when the predecessor was archived can land after
    // its state was dropped; the spawn is the last point to clear it.
    const store = makeStore(workspaceWith([unrelated, archived]));
    const merged = { number: 1131, url: "", title: "", state: "merged", mergeable: "unknown" };
    store.setState({
      prStates: { [NAME]: merged, eiger: merged },
      prSets: { [NAME]: [{ state: merged, checks: null }] },
    } as Partial<AppState>);

    await store.getState().spawnFromDraft("d1", "ship it", "claude", "claude-opus-5");

    expect(store.getState().prStates).toEqual({ eiger: merged });
    expect(store.getState().prSets).toEqual({});
    // What the spawn itself seeds for the agent is its own.
    expect(store.getState().managedLogs[NAME]).toHaveLength(1);
    expect(store.getState().sending[NAME]).toBe(true);
  });

  it("makes the new record visible immediately on a never-used name too", async () => {
    const store = makeStore(workspaceWith([unrelated]));

    await store.getState().spawnFromDraft("d1", "ship it", "claude", "claude-opus-5");

    const { selectedAgentId, workspace } = store.getState();
    expect(workspace?.agents.find((a) => a.id === selectedAgentId)).toEqual(fresh);
  });
});

describe("the composer's workspace type at spawn", () => {
  const local = {
    id: LOCAL_ENVIRONMENT_ID,
    name: "This Mac",
    kind: "local" as const,
    connection: "connected" as const,
  };

  beforeEach(() => {
    vi.clearAllMocks();
    spawnAgent.mockResolvedValue(fresh);
    sendUserMessage.mockResolvedValue(false);
    getWorkspace.mockResolvedValue(null);
  });
  afterEach(() => {
    setEnvironmentsSource(() => ({
      environments: { [LOCAL_ENVIRONMENT_ID]: local },
      activeEnvironmentId: LOCAL_ENVIRONMENT_ID,
    }));
  });

  // The chip on screen has the host's answer for the draft's inputs and shows
  // the pick: what it declares is sent wherever the control is offered.
  const spawnWithPick = async () => {
    const store = makeStore(workspaceWith([]));
    store.setState((s) => ({
      drafts: s.drafts.map((d) => ({ ...d, workspaceType: "box" as const })),
      workspaceTypes: {
        inputs: { repoPath: "/repos/app", provider: "claude" },
        answer: {
          key: workspaceTypesKey("/repos/app", "claude"),
          options: [
            { kind: "host", available: true, reason: null, default: true },
            { kind: "box", available: true, reason: null, default: false },
          ],
        },
        failedKey: null,
      },
    }));
    await store.getState().spawnFromDraft("d1", "ship it", "claude");
    return spawnAgent.mock.calls[0]?.at(-1);
  };

  it("sends an explicit pick from this Mac", async () => {
    expect(await spawnWithPick()).toBe("box");
  });

  it("does not send a pick while a paired host is active", async () => {
    setEnvironmentsSource(() => ({
      environments: {
        [LOCAL_ENVIRONMENT_ID]: local,
        studio: { id: "studio", name: "Studio", kind: "remote", connection: "connected" },
      },
      activeEnvironmentId: "studio",
    }));
    expect(await spawnWithPick()).toBeUndefined();
  });
});
