// @vitest-environment happy-dom
// Settings › Storage: the free space at once, then each workspace and project
// store as it is measured, one at a time; the largest of its own first, with
// what it shares beside it; and nothing for an item with no files on this Mac.

import { afterEach, describe, expect, it, vi } from "vitest";
import { api, type StorageHeld, type StorageItem } from "@/api";
import { fireEvent, render, screen } from "@/test/render";
import { StoragePane } from ".";

const GB = 1_000_000_000;

const workspace = (id: string): StorageItem => ({
  kind: "workspace",
  id,
  name: id,
  projectId: "p1",
});
const project: StorageItem = { kind: "project", id: "p1", name: "swifty", projectId: "p1" };

const held = (ownGb: number, sharedGb = 0): StorageHeld => ({
  ownBytes: ownGb * GB,
  allocatedBytes: (ownGb + sharedGb) * GB,
});

/** A promise the test settles by hand, to hold a measurement in flight. */
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((res) => {
    resolve = res;
  });
  return { promise, resolve };
}

const mount = (items: StorageItem[], sizes: Record<string, StorageHeld | Promise<StorageHeld>>) => {
  vi.spyOn(api, "storageOverview").mockResolvedValue({
    volume: { freeBytes: 146 * GB, totalBytes: 994 * GB },
    items,
  });
  const measure = vi
    .spyOn(api, "measureStorage")
    .mockImplementation((_kind, id) =>
      id in sizes ? Promise.resolve(sizes[id]) : Promise.reject(new Error("unreadable")),
    );
  render(<StoragePane />);
  return measure;
};

const rowNames = () =>
  Array.from(document.querySelectorAll(".set-row.compact .set-row-t")).map((el) => el.textContent);

afterEach(() => vi.restoreAllMocks());

describe("Settings › Storage", () => {
  it("lists what each workspace would free, largest first, with what it shares", async () => {
    mount([workspace("acadia"), workspace("jungfrau"), project], {
      acadia: held(4.1, 34),
      jungfrau: held(20),
      p1: held(4.8, 85),
    });

    await screen.findByText("146 GB of 994 GB");
    await vi.waitFor(() => expect(screen.queryByText("Measuring…")).toBeNull());

    expect(rowNames()).toEqual(["jungfrau", "acadia", "swifty"]);
    expect(screen.getByText("20 GB")).toBeTruthy();
    expect(screen.getByText("4.1 GB")).toBeTruthy();
    expect(screen.getByText("+ 34 GB shared")).toBeTruthy();
    expect(screen.getByText("+ 85 GB shared")).toBeTruthy();
    expect(screen.getAllByText("swifty")).toHaveLength(3);
  });

  it("measures one item at a time and shows each as it lands", async () => {
    const first = deferred<StorageHeld>();
    const measure = mount([workspace("acadia"), workspace("bali")], {
      acadia: first.promise,
      bali: held(8),
    });

    await vi.waitFor(() => expect(measure).toHaveBeenCalledTimes(1));
    expect(screen.getAllByText("Measuring…")).toHaveLength(3);

    first.resolve(held(4));
    await screen.findByText("8.0 GB");
    expect(measure).toHaveBeenCalledTimes(2);
    expect(rowNames()).toEqual(["bali", "acadia", "Nothing shared yet"]);
  });

  it("leaves out an item with nothing on this Mac and says when one cannot be read", async () => {
    mount([workspace("elsewhere"), workspace("broken")], { elsewhere: held(0) });

    await screen.findByText("Could not measure");
    await vi.waitFor(() => expect(screen.queryByText("Measuring…")).toBeNull());

    expect(rowNames()).toEqual(["broken", "Nothing shared yet"]);
  });

  it("shows nothing stale when measuring again fails", async () => {
    mount([workspace("acadia"), workspace("bali")], { acadia: held(4), bali: held(8) });
    await screen.findByText("4.0 GB");
    await vi.waitFor(() => expect(screen.queryByText("Measuring…")).toBeNull());

    vi.spyOn(api, "storageOverview").mockRejectedValue(new Error("offline"));
    fireEvent.click(screen.getByLabelText("Measure again"));

    await screen.findByText("Could not read this Mac's storage.");
    expect(screen.queryByText("Measuring…")).toBeNull();
    expect(rowNames()).toEqual([]);
    expect(screen.queryByText("146 GB of 994 GB")).toBeNull();
  });

  it("measures again on request", async () => {
    const measure = mount([workspace("acadia")], { acadia: held(4) });
    await screen.findByText("4.0 GB");

    fireEvent.click(screen.getByLabelText("Measure again"));

    await vi.waitFor(() => expect(measure).toHaveBeenCalledTimes(2));
  });
});
