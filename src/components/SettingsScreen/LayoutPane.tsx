import { useAppStore } from "@/store";
import { type FeatureItem, SetGroup, SetHead, SetRow, SetToggle } from "./primitives";

const SIDE_PANELS: FeatureItem[] = [
  { key: "git", title: "Git", sub: "Branch, changed files, and commit, push, and PR actions." },
  {
    key: "code",
    title: "Code",
    sub: "Browse and edit files, with a live feed of the agent's diffs.",
  },
  {
    key: "run",
    title: "Run",
    sub: "Start the project's dev server.",
  },
  { key: "terminal", title: "Terminal", sub: "Interactive shell scoped to the checkout." },
];

const HEADER: FeatureItem[] = [
  {
    key: "tokenUsage",
    title: "Token usage",
    sub: "Show how much of the context window is used, with a way to compact it.",
  },
];

const SIDEBAR: FeatureItem[] = [
  {
    key: "sidebarActiveFirst",
    title: "Active projects first",
    sub: "Keep projects with running or recent agents at the top.",
  },
];

const CONVERSATION: FeatureItem[] = [
  {
    key: "foldTurns",
    title: "Fold finished turns",
    sub: "Show the agent's work in a finished turn as one line above its reply.",
  },
  {
    key: "workPage",
    title: "Work page",
    sub: "Open a workspace on its work and next step, with the conversation one click away.",
  },
];

/** One toggle row per feature flag. */
function FeatureRows({ items }: { items: FeatureItem[] }) {
  const features = useAppStore((s) => s.features);
  const setFeature = useAppStore((s) => s.setFeature);
  return items.map((it) => (
    <SetRow key={it.key} title={it.title} sub={it.sub}>
      <SetToggle on={!!features[it.key]} onClick={() => setFeature(it.key, !features[it.key])} />
    </SetRow>
  ));
}

/** Settings › Interface › Layout: what appears where around an agent — the
 *  right-rail panels, the header's context badge, the sidebar's extras, and
 *  how a workspace opens and how much of a finished turn its conversation
 *  shows. Group labels and order match the quick-settings popover so the same
 *  toggle reads the same on both; Conversation is the pane's alone. */
export function LayoutPane() {
  return (
    <div className="set-pane">
      <SetHead
        eyebrow="Settings · Layout"
        title="Layout"
        desc="What appears around an agent while you work."
      />

      <SetGroup label="Side panels">
        <FeatureRows items={SIDE_PANELS} />
      </SetGroup>

      <SetGroup label="Header">
        <FeatureRows items={HEADER} />
      </SetGroup>

      <SetGroup label="Sidebar">
        <FeatureRows items={SIDEBAR} />
      </SetGroup>

      <SetGroup label="Conversation" last>
        <FeatureRows items={CONVERSATION} />
      </SetGroup>
    </div>
  );
}
