// Loads a checkout file's contents and routes to the right view: the image
// itself for an image, a "no preview" message for other binary / too-large /
// unreadable files, a loading state, or the editable FileEditor.
import { useState } from "react";
import type { AgentRecord, CheckoutFileContents, DiffBaseMode } from "@/api";
import { ImagePreview } from "@/components/RightPanel/ImagePreview";
import { basename, parentDir } from "@/util/format";
import { draftOf } from "./document";
import { FileEditor } from "./FileEditor";
import { useCheckoutFile } from "./useCheckoutFile";
import { ViewerHeader } from "./ViewerHeader";

interface FileViewerProps {
  agent: AgentRecord;
  path: string;
  diffBase: DiffBaseMode;
  onBack: () => void;
}

/** One load of the file and the view over it. An editor that must start over
 *  (the file moved under it and it has nothing to keep) asks for a reload,
 *  which is a fresh load: read again, routed again, a new editor. */
export function FileViewer(props: FileViewerProps) {
  const [load, setLoad] = useState(0);
  return <FileLoad key={load} {...props} onReload={() => setLoad((n) => n + 1)} />;
}

function FileLoad({
  agent,
  path,
  diffBase,
  onBack,
  onReload,
}: FileViewerProps & { onReload: () => void }) {
  const name = basename(path);
  const dir = parentDir(path);
  const { contents, error } = useCheckoutFile(agent.id, path, diffBase);

  // Edits kept from an earlier editor over this path (a save that failed, a
  // conflict not yet settled) are the file as far as the user is concerned:
  // they show whatever disk holds now, even something no editor would open.
  const draft = draftOf(agent.id, path);
  const editor = (file: CheckoutFileContents) => (
    <FileEditor
      key={`${agent.id}\n${path}`}
      agent={agent}
      path={path}
      name={name}
      dir={dir}
      file={file}
      diffBase={diffBase}
      onBack={onBack}
      onReload={onReload}
    />
  );
  if (draft) return editor(draft.getView().file);

  // A raster image has no text to edit. An SVG does, and goes to the editor,
  // which offers the preview.
  if (contents?.binary && contents.image) {
    return (
      <div className="fp-wrap">
        <ViewerHeader
          name={name}
          dir={dir}
          onBack={onBack}
          status={contents.status}
          dirty={false}
        />
        <ImagePreview image={contents.image} name={name} />
      </div>
    );
  }

  if (error || (contents && (contents.binary || contents.too_large))) {
    return (
      <div className="fp-wrap">
        <ViewerHeader
          name={name}
          dir={dir}
          onBack={onBack}
          status={contents?.status ?? null}
          dirty={false}
        />
        <div className="empty-msg" style={{ margin: "auto" }}>
          <div className="et">No preview</div>
          <div>
            {contents?.too_large
              ? "This file is too large to show here."
              : contents?.binary
                ? "This is a binary file."
                : "This file can't be shown here."}
          </div>
        </div>
      </div>
    );
  }

  if (!contents) {
    return (
      <div className="fp-wrap">
        <ViewerHeader name={name} dir={dir} onBack={onBack} status={null} dirty={false} />
        <div className="empty-msg" style={{ margin: "auto" }}>
          <div className="et">Loading…</div>
        </div>
      </div>
    );
  }

  return editor(contents);
}
