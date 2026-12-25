// @vitest-environment happy-dom
import { describe, expect, it, vi } from "vitest";
import type { DirListing } from "@/api";
import { act, renderHook } from "@/test/render";
import { folderRow, useFileSource } from "./files";

describe("useFileSource", () => {
  const NAME = "V2 prototype · press play-html";
  const listings: Record<string, DirListing> = {
    "~/Downloads": {
      base: "/Users/u/Downloads",
      entries: [{ name: NAME, is_dir: true }],
    },
    [`~/Downloads/${NAME}`]: {
      base: `/Users/u/Downloads/${NAME}`,
      entries: [{ name: "README.md", is_dir: false }],
    },
  };
  const span = { start: 0, end: 0 };

  it("drills into a folder with spaces in its name and offers the folder itself", async () => {
    const attachFsDir = vi.fn();
    const listDir = vi.fn(async (path: string) => {
      const listing = listings[path];
      if (!listing) throw new Error(`no such directory: ${path}`);
      return listing;
    });
    const { result, rerender } = renderHook(
      ({ query }: { query: string }) =>
        useFileSource({ query, listDir, addPaths: vi.fn(), attachFsDir }),
      { initialProps: { query: "~/Downloads/V2" } },
    );
    await act(async () => {});
    expect(result.current.rows.map((r) => r.title)).toEqual([`${NAME}/`]);

    // Picking the directory keeps it one token and steps inside it.
    const drilled = result.current.pick(0, span);
    expect(drilled).toEqual({ replace: "@~/Downloads/V2\\ prototype\\ ·\\ press\\ play-html/" });

    rerender({ query: drilled?.replace.slice(1) ?? "" });
    await act(async () => {});
    expect(listDir).toHaveBeenLastCalledWith(`~/Downloads/${NAME}`);
    expect(result.current.rows[0]).toMatchObject({
      title: `${NAME}/`,
      detail: "Give the agent this folder",
    });
    expect(result.current.rows[1]?.title).toBe("README.md");

    expect(result.current.pick(0, span)).toEqual({ replace: "" });
    expect(attachFsDir).toHaveBeenCalledExactlyOnceWith(`/Users/u/Downloads/${NAME}`);
  });
});

describe("folderRow", () => {
  it("offers the listed folder itself once the user is inside it", () => {
    expect(folderRow("/Users/u/Projects/app", "~/Projects/app", "", true)).toEqual({
      title: "app/",
      detail: "Give the agent this folder",
      icon: { glyph: "folder" },
    });
    // A trailing slash on the listing's base names the same folder.
    expect(folderRow("/Users/u/Projects/app/", "~/Projects/app/", "", true)?.title).toBe("app/");
  });

  it("stays out of the way while a name is being typed", () => {
    expect(folderRow("/Users/u/Projects", "~/Projects", "ap", true)).toBeNull();
  });

  it("is not offered where folders can't be attached", () => {
    expect(folderRow("/Users/u/Projects/app", "~/Projects/app", "", false)).toBeNull();
  });

  it("never offers the root, a top-level folder, or home as typed", () => {
    expect(folderRow("/", "/", "", true)).toBeNull();
    expect(folderRow("/Users", "/Users", "", true)).toBeNull();
    expect(folderRow("/Users/u", "~", "", true)).toBeNull();
    expect(folderRow("/Users/u", "~/", "", true)).toBeNull();
  });
});
