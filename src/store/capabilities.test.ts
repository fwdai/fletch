// The gate predicate. Two rules do all the work: the local environment is never
// gated, and a remote one is judged by op name against what the host said it
// answers — or, from a host that said nothing, against the v2 default set.

import { describe, expect, it } from "vitest";
import type { HostProvider } from "@/remote/types";
import { V2_DEFAULT_OPS } from "@/remote/types";
import {
  anyGateReason,
  closedGates,
  GATES,
  type GateName,
  gateReason,
  hostAccountNote,
  hostProvidersNote,
  hostReviewNote,
  hostSignInFix,
  hostSkew,
  hostVersionLabel,
  providerReason,
  requiredOps,
} from "./capabilities";
import type { EnvironmentEntry } from "./environments";

const local: EnvironmentEntry = {
  id: "local",
  name: "This Mac",
  kind: "local",
  connection: "connected",
};

const host = (ops?: string[], features: string[] = []): EnvironmentEntry => ({
  id: "host-key-1",
  name: "Cloud box",
  kind: "remote",
  connection: "connected",
  ...(ops ? { protocol: { version: 2, ops, events: [], features } } : {}),
});

/** Every op any gate names: what a host has to answer for the app to offer it
 *  everything that can be offered remotely. Derived from the table, so a gate
 *  added later cannot quietly fall out of the fixtures below. */
const GATED_OPS: string[] = (Object.keys(GATES) as GateName[]).flatMap((g) => [...requiredOps(g)]);

/** The named behaviour `gate` needs beside its ops, if any. */
const featureOf = (gate: GateName): string | undefined =>
  (GATES[gate] as { feature?: string }).feature;

/** Every feature any gate names, derived from the table like the ops. */
const GATED_FEATURES: string[] = (Object.keys(GATES) as GateName[]).flatMap(
  (g) => featureOf(g) ?? [],
);

/** A host that answers and does everything this app gates on. */
const current = (without: string[] = []): EnvironmentEntry =>
  host([...V2_DEFAULT_OPS, ...GATED_OPS.filter((op) => !without.includes(op))], GATED_FEATURES);

/** Whether a host from before the descriptor closes `gate` by itself: it
 *  answers the v2 set and has no named behaviour. */
const closedOnOldHost = (gate: GateName): boolean =>
  featureOf(gate) !== undefined || !requiredOps(gate).every((op) => V2_DEFAULT_OPS.includes(op));

/** The gates a host from before the descriptor closes by itself: those needing
 *  something the v2 set it answers does not carry. */
const OLD_HOST_CLOSED = (Object.keys(GATES) as GateName[]).filter(closedOnOldHost).length;

describe("gateReason", () => {
  // `ops` is scoped per device (`dispatch::ops_for`): one paired to observe is
  // told `box_list` and not `box_stop`, so it sees VMs it may not stop.
  it("lets a device see VMs without offering it Stop", () => {
    const observer = host(["box_list"]);
    expect(gateReason(observer, "vmList")).toBeNull();
    expect(gateReason(observer, "stopVm")).toBe(GATES.stopVm.reason);
    expect(gateReason(host(["box_list", "box_stop"]), "stopVm")).toBeNull();
  });

  it("lets a device read VM setup without offering it the actions", () => {
    const observer = host(["box_runtime_probe", "box_image_status"]);
    expect(gateReason(observer, "vmSetup")).toBe(GATES.vmSetup.reason);
    expect(
      gateReason(host(["box_image_install", "box_image_cancel", "box_tools_retry"]), "vmSetup"),
    ).toBeNull();
  });

  it("never gates the local environment", () => {
    for (const gate of Object.keys(GATES) as (keyof typeof GATES)[]) {
      expect(gateReason(local, gate)).toBeNull();
    }
  });

  it("opens autopilot on a host that runs it, like any other op", () => {
    // The loop runs on the host, so the switches are an ordinary op there.
    expect(gateReason(host([...V2_DEFAULT_OPS]), "autopilot")).toBe(GATES.autopilot.reason);
    expect(gateReason(host([...V2_DEFAULT_OPS, "autopilot_set"]), "autopilot")).toBeNull();
  });

  it("keeps account switching closed on a host that switches but cannot list its accounts", () => {
    // The picker would otherwise offer this Mac's accounts for the host's agent.
    const switchOnly = host([...V2_DEFAULT_OPS, "switch_agent_account"]);
    expect(gateReason(switchOnly, "switchAccount")).toBe(GATES.switchAccount.reason);
    const both = host([...V2_DEFAULT_OPS, "switch_agent_account", "list_provider_accounts"]);
    expect(gateReason(both, "switchAccount")).toBeNull();
  });

  it("opens the add-project flows a host can see through to the end", () => {
    // Browsing the disk (`list_dir`), pinning the folder and cloning have all
    // been on the wire since v2, so even a host that reported no descriptor
    // takes a project — but creating one is a different story (below).
    expect(gateReason(host(), "openProject")).toBeNull();
    expect(gateReason(host([...V2_DEFAULT_OPS]), "openProject")).toBeNull();
    expect(gateReason(host([...V2_DEFAULT_OPS]), "cloneProject")).toBeNull();
    // A host that says it does not answer the ops is taken at its word.
    expect(gateReason(host(["get_workspace"]), "openProject")).toBe(GATES.openProject.reason);
  });

  it("closes every add-project flow on a host that cannot list a directory", () => {
    // The folder each of them needs is browsed over `list_dir`, so a host
    // answering everything else still has nowhere to send the user first.
    const blind = host([...V2_DEFAULT_OPS, "create_repo"].filter((op) => op !== "list_dir"));

    expect(gateReason(blind, "openProject")).toBe(GATES.openProject.reason);
    expect(gateReason(blind, "cloneProject")).toBe(GATES.cloneProject.reason);
    expect(gateReason(blind, "createProject")).toBe(GATES.createProject.reason);
  });

  it("closes cloning on a host that has no GitHub reads to build the picker on", () => {
    const noGh = host([...V2_DEFAULT_OPS].filter((op) => op !== "gh_repo_list"));

    expect(gateReason(noGh, "cloneProject")).toBe(GATES.cloneProject.reason);
    // …and only that one: pinning a folder asks GitHub nothing.
    expect(gateReason(noGh, "openProject")).toBeNull();
  });

  it("keeps creating a project closed until a host offers `create_repo`", () => {
    // Outside the v2 set, so a host from before the op is closed — and it opens
    // by itself the moment one advertises it.
    expect(gateReason(host(), "createProject")).toBe(GATES.createProject.reason);
    expect(gateReason(host([...V2_DEFAULT_OPS]), "createProject")).toBe(GATES.createProject.reason);
    expect(gateReason(host([...V2_DEFAULT_OPS, "create_repo"]), "createProject")).toBeNull();
  });

  it("gates the project settings page on every op the page can call", () => {
    // One gate for the page, and it names the whole family: a host answering
    // the rename but not the detach would otherwise be offered a page whose
    // other half fails on click.
    expect(gateReason(host(), "projectAdmin")).toBe(GATES.projectAdmin.reason);
    expect(gateReason(host([...V2_DEFAULT_OPS]), "projectAdmin")).toBe(GATES.projectAdmin.reason);

    const settings = requiredOps("projectAdmin");
    expect(gateReason(host([...V2_DEFAULT_OPS, ...settings]), "projectAdmin")).toBeNull();
    // Any one of them missing closes it again — including `list_dir`, which
    // attach and relocate browse the host's disk with.
    for (const missing of settings) {
      const partial = host([...V2_DEFAULT_OPS, ...settings].filter((op) => op !== missing));
      expect(gateReason(partial, "projectAdmin")).toBe(GATES.projectAdmin.reason);
    }
  });

  it("gates the host's settings by group, so a device without publish keeps the rest", () => {
    // A host from before the settings ops offers none of the three groups.
    for (const gate of ["hostSettings", "publishSettings", "projectSettings"] as const) {
      expect(gateReason(host([...V2_DEFAULT_OPS]), gate)).toBe(GATES[gate].reason);
    }
    // A `control` device's descriptor: every settings op but the five that
    // decide how publishing happens and the one that chooses a program the
    // host runs (docs/remote-protocol.md, "Scopes").
    const control = host([
      ...V2_DEFAULT_OPS,
      ...requiredOps("hostSettings"),
      ...requiredOps("projectSettings"),
    ]);
    expect(requiredOps("hostSettings")).not.toContain("set_agent_bin_override");
    expect(gateReason(control, "hostSettings")).toBeNull();
    expect(gateReason(control, "projectSettings")).toBeNull();
    expect(gateReason(control, "publishSettings")).toBe(GATES.publishSettings.reason);
    expect(gateReason(control, "agentBinary")).toBe(GATES.agentBinary.reason);
    expect(
      gateReason(host([...V2_DEFAULT_OPS, ...requiredOps("agentBinary")]), "agentBinary"),
    ).toBeNull();
    expect(
      gateReason(host([...V2_DEFAULT_OPS, ...requiredOps("publishSettings")]), "publishSettings"),
    ).toBeNull();
  });

  it("reads a host that reported no descriptor as the v2 default set", () => {
    const old = host();

    // Every op-backed gate names something the v2 set does not carry, which is
    // exactly why each one is a gate.
    expect(gateReason(old, "sideShell")).toBe(GATES.sideShell.reason);
    expect(gateReason(old, "runScripts")).toBe(GATES.runScripts.reason);
    expect(gateReason(old, "workflows")).toBe(GATES.workflows.reason);
    expect(gateReason(old, "roadmap")).toBe(GATES.roadmap.reason);
    expect(gateReason(old, "fork")).toBe(GATES.fork.reason);
    expect(gateReason(old, "rewind")).toBe(GATES.rewind.reason);
    // Added after the descriptor existed, so a host that reports none is too
    // old for them — which is the whole reason they are gates and not calls.
    expect(gateReason(old, "mergePr")).toBe(GATES.mergePr.reason);
    expect(gateReason(old, "restore")).toBe(GATES.restore.reason);
    expect(gateReason(old, "pull")).toBe(GATES.pull.reason);
    expect(gateReason(old, "rebase")).toBe(GATES.rebase.reason);
    expect(gateReason(old, "stash")).toBe(GATES.stash.reason);
    expect(gateReason(old, "discardChanges")).toBe(GATES.discardChanges.reason);
    expect(gateReason(old, "abortMerge")).toBe(GATES.abortMerge.reason);
    expect(gateReason(old, "clearCheckoutConfig")).toBe(GATES.clearCheckoutConfig.reason);
  });

  it("opens the newly exposed ops on a host that advertises them", () => {
    const current = host([
      ...V2_DEFAULT_OPS,
      "merge_pr",
      "restore_agent",
      "pull_agent",
      "rebase_agent",
      "stash_agent",
      "discard_agent_changes",
      "abort_merge_agent",
      "clear_checkout_config",
    ]);

    expect(gateReason(current, "mergePr")).toBeNull();
    expect(gateReason(current, "restore")).toBeNull();
    expect(gateReason(current, "pull")).toBeNull();
    expect(gateReason(current, "rebase")).toBeNull();
    expect(gateReason(current, "stash")).toBeNull();
    expect(gateReason(current, "discardChanges")).toBeNull();
    expect(gateReason(current, "abortMerge")).toBeNull();
    expect(gateReason(current, "clearCheckoutConfig")).toBeNull();
  });

  it("keeps the withheld branch delete closed on a host that answers everything else", () => {
    // `delete_branch_agent` is off the wire on purpose — it writes in the
    // user's real clone, not the agent's checkout — so no host advertises it
    // and this gate never opens remotely, however new the host is.
    const current = host([...V2_DEFAULT_OPS, "pull_agent", "abort_merge_agent"]);

    expect(gateReason(current, "deleteBranch")).toBe(GATES.deleteBranch.reason);
    expect(gateReason(host(), "deleteBranch")).toBe(GATES.deleteBranch.reason);
    // …and is still open on this Mac, where the command is a desktop command.
    expect(gateReason(local, "deleteBranch")).toBeNull();
  });

  it("opens workflows and the roadmap on a host that answers their ops", () => {
    // The whole point of exposing the two families: no client-side rule to
    // change, just the names arriving in the descriptor.
    const current = host([...V2_DEFAULT_OPS, "wf_list_runs", "roadmap_create_item"]);

    expect(gateReason(current, "workflows")).toBeNull();
    expect(gateReason(current, "roadmap")).toBeNull();
  });

  it("keeps the roadmap closed on a host that only has the planning-chat reads", () => {
    // `roadmap_list_items` has been on the wire since the phone's planning
    // chat, so gating the board on it would have opened a tab whose every
    // write failed as `unknown op`. The gate names a board *write* instead.
    const planningOnly = host([
      ...V2_DEFAULT_OPS,
      "roadmap_list_items",
      "roadmap_update_item",
      "roadmap_discard_proposal",
    ]);

    expect(gateReason(planningOnly, "roadmap")).toBe(GATES.roadmap.reason);
  });

  it("opens a gate the host says it answers", () => {
    const withShell = host([...V2_DEFAULT_OPS, "open_agent_shell"]);

    expect(gateReason(withShell, "sideShell")).toBeNull();
    // …and only that one.
    expect(gateReason(withShell, "runScripts")).toBe(GATES.runScripts.reason);
  });

  it("takes a host at its word even when it drops an op the default set had", () => {
    const narrow = host(["get_workspace"]);

    expect(gateReason(narrow, "sideShell")).toBe(GATES.sideShell.reason);
  });
});

describe("anyGateReason", () => {
  it("is null for the local environment", () => {
    expect(anyGateReason(local, ["openProject", "cloneProject", "createProject"])).toBeNull();
  });

  it("gives the first gate's reason when the host can run none of them", () => {
    // No `list_dir`, so every route into adding a project is closed.
    const blind = host([...V2_DEFAULT_OPS].filter((op) => op !== "list_dir"));

    expect(anyGateReason(blind, ["openProject", "cloneProject", "createProject"])).toBe(
      GATES.openProject.reason,
    );
  });

  it("is null while one of them is open, whichever it is", () => {
    // Creating a repo is closed on every host today; cloning is not, so a
    // control that leads to both is still worth offering.
    const usual = host([...V2_DEFAULT_OPS]);

    expect(anyGateReason(usual, ["createProject", "cloneProject"])).toBeNull();
    expect(anyGateReason(usual, ["cloneProject", "createProject"])).toBeNull();
    // …and closed on its own, which is what the row inside the menu says.
    expect(anyGateReason(usual, ["createProject"])).toBe(GATES.createProject.reason);
  });
});

describe("closedGates", () => {
  it("closes nothing on the local environment", () => {
    expect(closedGates(local)).toEqual([]);
  });

  it("lists every closed gate with the reason its control shows", () => {
    const old = host();

    // A host from before the descriptor answers the v2 set: every gate needing
    // an op that landed after that set is closed.
    const expected = (Object.keys(GATES) as GateName[]).filter(closedOnOldHost);
    expect(expected.length).toBeGreaterThan(0);
    expect(closedGates(old).map((g) => g.name)).toEqual(expected);
    for (const gate of closedGates(old)) {
      expect(gate.reason).toBe(gateReason(old, gate.name));
      expect(gate.label).toBe(GATES[gate.name].label);
    }
  });

  it("closes nothing on a host that answers every gated op and has every gated feature", () => {
    expect(closedGates(current())).toEqual([]);
  });

  it("closes a gate on a missing feature alone, the ops all answered", () => {
    // The release before the built-in reviewer: `review_start` is on the wire
    // and refuses until a custom reviewer exists.
    const before = host([...V2_DEFAULT_OPS, ...GATED_OPS]);
    expect(closedGates(before).map((g) => g.name)).toEqual(["reviewBuiltIn"]);
    expect(gateReason(before, "review")).toBeNull();
    expect(gateReason(before, "reviewBuiltIn")).toBe(GATES.reviewBuiltIn.reason);
    expect(gateReason(current(), "reviewBuiltIn")).toBeNull();
    // Never gated locally, and closed with its op on a host from before both.
    expect(gateReason(local, "reviewBuiltIn")).toBeNull();
    expect(gateReason(host(), "reviewBuiltIn")).toBe(GATES.reviewBuiltIn.reason);
    // The feature without the op is not a reviewer either.
    expect(gateReason(host([...V2_DEFAULT_OPS], GATED_FEATURES), "reviewBuiltIn")).toBe(
      GATES.reviewBuiltIn.reason,
    );
  });
});

describe("hostSkew", () => {
  const CLIENT = "0.7.32";
  const withVersion = (env: EnvironmentEntry, appVersion: string): EnvironmentEntry => ({
    ...env,
    appVersion,
  });

  it("says nothing about the local environment", () => {
    expect(hostSkew(local, CLIENT)).toBeNull();
  });

  it("says nothing about a host that has not answered a handshake yet", () => {
    // No descriptor and not connected: reading the missing one as the v2 set
    // here would accuse a host of gaps it may not have.
    expect(hostSkew({ ...host(), connection: "connecting" }, CLIENT)).toBeNull();
    expect(hostSkew({ ...host(), connection: "error", error: "offline" }, CLIENT)).toBeNull();
  });

  it("says nothing about a connected host that answers every gated op", () => {
    expect(hostSkew(current(), CLIENT)).toBeNull();
  });

  it("names the gaps while there are few of them", () => {
    // Everything but forking and restoring a session.
    const missing = ["fork_agent", "restore_agent"];
    const nearly = current(missing);

    const skew = hostSkew(withVersion(nearly, "0.7.30"), CLIENT);

    expect(skew?.closed.map((g) => g.name)).toEqual(["fork", "restore"]);
    expect(skew?.summary).toBe("Forking and Restoring a session unavailable on this host");
  });

  it("counts them once a list would be too long, and reports both versions", () => {
    const skew = hostSkew(withVersion(host(), "0.7.30"), CLIENT);

    // Every gate whose op landed after the v2 set this host answers.
    expect(skew?.closed).toHaveLength(OLD_HOST_CLOSED);
    expect(skew?.summary).toBe(`${OLD_HOST_CLOSED} features unavailable on this host`);
    expect(skew?.tip).toContain(`Merging a PR: ${GATES.mergePr.reason}`);
    expect(skew?.tip).toContain(`Autopilot: ${GATES.autopilot.reason}`);
    // Reported side by side, never compared: the list above is the op table's
    // answer, not this line's.
    expect(skew?.tip.split("\n").at(-1)).toBe("Host 0.7.30 · this app 0.7.32");
  });

  it("owns up to a host that reported no version", () => {
    expect(hostSkew(host(), CLIENT)?.tip.split("\n").at(-1)).toBe(
      "Host version unknown · this app 0.7.32",
    );
  });
});

describe("hostVersionLabel", () => {
  it("is null for the local environment and for a host that reported none", () => {
    expect(hostVersionLabel({ ...local, appVersion: "0.7.32" })).toBeNull();
    expect(hostVersionLabel(host())).toBeNull();
  });

  it("labels the version the host reported", () => {
    expect(hostVersionLabel({ ...host(), appVersion: "0.7.30" })).toBe("v0.7.30");
  });
});

// ── Which providers a host can run ──────────────────────────────────────────

const provider = (over: Partial<HostProvider> & { id: string }): HostProvider => ({
  label: over.id,
  installed: true,
  version: "1.0.0",
  auth: "signed_in",
  loginCommand: `${over.id} login`,
  ...over,
});

const withProviders = (providers: HostProvider[]): EnvironmentEntry => ({
  ...host(["host_providers"]),
  providers,
});

describe("providerReason", () => {
  it("never blocks the local environment, whatever it happens to carry", () => {
    // The field is remote-only, so this is the belt-and-braces case: even a
    // local entry that somehow held provider rows must not gate This Mac.
    expect(providerReason({ ...local, providers: [provider({ id: "claude" })] }, "claude")).toBe(
      null,
    );
  });

  it("blocks nothing while the host has said nothing", () => {
    // A host not greeted yet, and one too old to answer the op, look the same
    // from here — and both offer every provider, as before the op existed.
    expect(providerReason(host(), "claude")).toBeNull();
    expect(providerReason(host(["host_providers"]), "claude")).toBeNull();
  });

  it("blocks nothing for a provider the host did not list", () => {
    expect(providerReason(withProviders([provider({ id: "claude" })]), "codex")).toBeNull();
  });

  it("names the host for a CLI that is not there", () => {
    const env = withProviders([
      provider({ id: "cursor", installed: false, version: null, auth: null }),
    ]);
    expect(providerReason(env, "cursor")).toBe("Not installed on Cloud box");
  });

  it("quotes the host CLI's login for a signed-out provider", () => {
    const env = withProviders([provider({ id: "claude", auth: "signed_out" })]);
    expect(providerReason(env, "claude")).toBe(
      "Not signed in on Cloud box — run `fletch-host provider login claude` there",
    );
  });

  it("says where the credential comes from when the CLI has no login command", () => {
    // antigravity and pi: `fletch-host provider login` would have nothing to
    // run, so pointing at it would be a dead end.
    const env = withProviders([
      provider({ id: "antigravity", auth: "signed_out", loginCommand: null }),
    ]);
    expect(providerReason(env, "antigravity")).toBe(
      "Not signed in on Cloud box — sign it in there; its CLI has no login command",
    );
  });

  it("does not block on a probe that could not tell", () => {
    // `unknown` is the absence of an answer, not a claim of signed-out.
    const env = withProviders([provider({ id: "pi", auth: "unknown" })]);
    expect(providerReason(env, "pi")).toBeNull();
  });
});

describe("hostSignInFix", () => {
  it("quotes the host's own sign-in command for the provider", () => {
    const env = withProviders([provider({ id: "claude", auth: "signed_out" })]);
    expect(hostSignInFix(env, "claude")).toBe(
      "On Cloud box: run `fletch-host provider login claude` there.",
    );
  });

  it("says so when the provider's CLI has no login command", () => {
    const env = withProviders([
      provider({ id: "antigravity", auth: "signed_out", loginCommand: null }),
    ]);
    expect(hostSignInFix(env, "antigravity")).toBe(
      "On Cloud box: sign it in there; its CLI has no login command.",
    );
  });

  // The agent's own failure is what the notice is about: the handshake's
  // answer may be older than it, or missing.
  it("still names the host when its last answer reads otherwise or lists nothing", () => {
    const signedIn = withProviders([provider({ id: "claude", auth: "signed_in" })]);
    expect(hostSignInFix(signedIn, "claude")).toBe(
      "On Cloud box: run `fletch-host provider login claude` there.",
    );
    expect(hostSignInFix(host(), "claude")).toBe("On Cloud box: sign it in there.");
  });

  // The host's login command signs in the provider's default login only.
  it("sends a managed account to the host's Settings, not to the login command", () => {
    const env = withProviders([provider({ id: "claude", auth: "signed_out" })]);
    const fix = hostSignInFix(env, "claude", "work");
    expect(fix).toBe("On Cloud box: sign the account work in under Settings › Providers there.");
    expect(fix).not.toContain("fletch-host provider login");
  });
});

describe("hostProvidersNote", () => {
  it("is null for the local environment and for a host that has not answered", () => {
    expect(hostProvidersNote(local)).toBeNull();
    expect(hostProvidersNote(host(["host_providers"]))).toBeNull();
  });

  it("is null when every provider is installed and signed in", () => {
    expect(hostProvidersNote(withProviders([provider({ id: "claude" })]))).toBeNull();
  });

  it("names the signed-out ones first, then the missing ones", () => {
    const note = hostProvidersNote(
      withProviders([
        provider({ id: "claude", auth: "signed_out" }),
        provider({ id: "codex", auth: "signed_out" }),
        provider({ id: "cursor", installed: false, version: null, auth: null }),
        provider({ id: "opencode" }),
      ]),
    );
    expect(note?.summary).toBe("claude, codex not signed in · cursor not installed");
    expect(note?.tip.split("\n")).toHaveLength(3);
    expect(note?.tip).toContain("run `fletch-host provider login claude` there");
    expect(note?.tip).toContain("cursor: not installed on Cloud box");
  });

  it("says nothing about a provider whose login state is unknown", () => {
    expect(hostProvidersNote(withProviders([provider({ id: "pi", auth: "unknown" })]))).toBeNull();
  });
});

describe("hostReviewNote", () => {
  const named = (env: EnvironmentEntry, name: string): EnvironmentEntry => ({ ...env, name });

  it("says nothing while no host is paired", () => {
    expect(hostReviewNote([local])).toBeNull();
  });

  it("says the page is This Mac's and a host picks its own reviewer", () => {
    expect(hostReviewNote([local, current()])).toBe(
      "These settings are This Mac's. Cloud box picks its own reviewer, from the agents on it.",
    );
    expect(hostReviewNote([local, current(), named(current(), "Studio")])).toBe(
      "These settings are This Mac's. Each paired host picks its own reviewer, from the agents on it.",
    );
  });

  it("names the connected hosts from before the built-in reviewer", () => {
    const before = host([...V2_DEFAULT_OPS, ...GATED_OPS]);
    expect(hostReviewNote([local, before])).toContain(
      "Cloud box has no built-in reviewer: update it, or add a Reviewer agent there.",
    );
    expect(hostReviewNote([local, before, named(before, "Studio")])).toContain(
      "Cloud box and Studio have no built-in reviewer: update them, or add a Reviewer agent there.",
    );
    // A host that runs no review at all is the host note's to report, and one
    // that has not answered a handshake has said nothing yet.
    expect(hostReviewNote([local, host()])).not.toContain("built-in");
    expect(hostReviewNote([local, { ...before, connection: "connecting" }])).not.toContain(
      "built-in",
    );
  });
});

describe("hostAccountNote", () => {
  it("says nothing while no host is paired, when the page can only be this Mac's", () => {
    expect(hostAccountNote([local])).toBeNull();
  });

  it("names the one paired host and how its own sign-in is done, whatever it answers", () => {
    // Not op-backed: the account controls act on this Mac whichever hosts are
    // paired, so a host that has not been greeted yet gets the same sentence.
    const note = hostAccountNote([local, host()]);
    expect(note).toContain("This Mac's");
    expect(note).toContain("Cloud box");
    expect(note).toContain("fletch-host github login");
  });

  it("speaks for every host once there are several", () => {
    const studio: EnvironmentEntry = { ...host(), id: "host-key-2", name: "Studio" };
    const note = hostAccountNote([local, host(), studio]);
    expect(note).toContain("Each paired host");
    expect(note).not.toContain("Cloud box");
  });
});
