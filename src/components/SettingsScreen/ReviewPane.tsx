import { useMemo } from "react";
import { Icon } from "@/components/Icon";
import { Button } from "@/components/ui/Button";
import { Select, type SelectOption } from "@/components/ui/Select";
import { REVIEWER_PRESET } from "@/starterPack";
import { useAppStore } from "@/store";
import { hostReviewNote, useGate } from "@/store/capabilities";
import { REVIEWER_NAME, resolveReviewer } from "@/store/review";
import { Mono } from "./CustomAgents/Mono";
import { SetGroup, SetHead, SetRow, SetToggle } from "./primitives";

/** The `review.agent` value for "let the host pick": the agent named
 *  Reviewer when there is one, else its built-in reviewer. */
const DEFAULT_PICK = "";

/** The local reviewer on This Mac: whether it runs when a PR opens, and who
 *  does the reviewing — the built-in reviewer until a custom agent is picked.
 *  A custom agent is the whole brief — what it pays attention to — so editing
 *  it is the way to shape reviews. The page is This Mac's whichever hosts are
 *  paired (a host picks its reviewer from its own library), and says so while
 *  one is. */
export function ReviewPane() {
  const onPrOpen = useAppStore((s) => s.reviewOnPrOpen);
  const setOnPrOpen = useAppStore((s) => s.setReviewOnPrOpen);
  const pickedId = useAppStore((s) => s.reviewAgentId);
  const setReviewAgent = useAppStore((s) => s.setReviewAgent);
  const agents = useAppStore((s) => s.customAgents);
  const createCustomAgent = useAppStore((s) => s.createCustomAgent);
  const openSettingsScreen = useAppStore((s) => s.openSettingsScreen);
  const setLastError = useAppStore((s) => s.setLastError);
  // The loop runs on the host, so a host from before it has nothing to set.
  const gate = useGate("review");
  const tip = gate ?? undefined;
  const hostNote = useAppStore((s) => hostReviewNote(Object.values(s.environments)));

  const effective = useMemo(() => resolveReviewer(agents, pickedId), [agents, pickedId]);
  const seeded = agents.some((a) => a.name.trim().toLowerCase() === REVIEWER_NAME.toLowerCase());
  // The picked id, or the default when it points nowhere (a deleted agent).
  const value = agents.some((a) => a.id === pickedId) ? pickedId : DEFAULT_PICK;

  const options: SelectOption<string>[] = [
    {
      value: DEFAULT_PICK,
      label: seeded ? `${REVIEWER_NAME} (default)` : "Built-in (default)",
      hint: seeded ? "the starter pack's reviewer" : "the coding agent's own provider",
    },
    ...agents.map((a) => ({
      value: a.id,
      label: a.name,
      hint: a.base,
      icon: <Mono name={a.name} hue={a.color} size={16} />,
    })),
  ];

  const createReviewer = async () => {
    try {
      const created = await createCustomAgent(REVIEWER_PRESET);
      await setReviewAgent(created.id);
    } catch (e) {
      setLastError(`Couldn't create the Reviewer: ${e}`);
    }
  };

  return (
    <div className="set-pane">
      <SetHead
        eyebrow="Settings · Review"
        title="Review"
        desc="How a second agent checks changes before they ship."
      />

      <SetGroup label="When">
        <SetRow
          title="Review on PR open"
          sub="Review each PR when it opens, and again after the agent addresses findings."
        >
          <SetToggle
            on={onPrOpen}
            onClick={() => void setOnPrOpen(!onPrOpen)}
            disabled={!!gate}
            tip={tip}
          />
        </SetRow>
      </SetGroup>

      <SetGroup label="Who" last>
        <SetRow
          title="Reviewer"
          sub={
            effective
              ? `${effective.name} reviews on ${effective.base}${effective.model ? ` · ${effective.model}` : ""}.`
              : "The built-in reviewer, on the same provider as the agent whose change it reads."
          }
        >
          <Select<string>
            value={value}
            ariaLabel="Reviewer"
            options={options}
            disabled={!!gate}
            onChange={(v) => void setReviewAgent(v)}
          />
        </SetRow>
        <SetRow
          title={effective ? `Edit ${effective.name}'s brief` : "Customize the reviewer"}
          sub={
            effective
              ? "Tell it what to flag and what to leave alone."
              : "Create a Reviewer agent from the built-in brief, with a model and brief you can edit."
          }
        >
          {effective ? (
            <Button
              variant="outline"
              size="sm"
              onClick={() => openSettingsScreen("agents", `edit-custom-agent:${effective.id}`)}
            >
              <Icon name="edit" size={12} /> Edit brief
            </Button>
          ) : (
            <Button variant="outline" size="sm" onClick={() => void createReviewer()}>
              <Icon name="plus" size={12} /> Create Reviewer
            </Button>
          )}
        </SetRow>
      </SetGroup>
      {hostNote && <div className="set-gh-hint text-sm">{hostNote}</div>}
    </div>
  );
}
