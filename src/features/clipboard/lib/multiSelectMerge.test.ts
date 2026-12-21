import { describe, expect, it } from "vitest";
import { getSelectionMergeState, toggleSelectedId } from "./multiSelectMerge";

const entry = (content_type: string) => ({ content_type });

describe("getSelectionMergeState", () => {
  it("blocks an empty selection", () => {
    expect(getSelectionMergeState([])).toEqual({ canMerge: false, reason: "empty" });
  });

  it("allows text, rich text and image mixes", () => {
    expect(getSelectionMergeState([entry("text"), entry("rich_text"), entry("image")]))
      .toEqual({ canMerge: true, reason: null });
  });

  it("allows file-only selections", () => {
    expect(getSelectionMergeState([entry("file"), entry("file")]).canMerge).toBe(true);
  });

  it("blocks files mixed with other types", () => {
    expect(getSelectionMergeState([entry("file"), entry("text")]))
      .toEqual({ canMerge: false, reason: "file_mixed" });
  });

  it("blocks unsupported types such as video", () => {
    expect(getSelectionMergeState([entry("text"), entry("video")]))
      .toEqual({ canMerge: false, reason: "unsupported" });
  });
});

describe("toggleSelectedId", () => {
  it("keeps selection order and removes on second toggle", () => {
    expect(toggleSelectedId([3, 1], 2)).toEqual([3, 1, 2]);
    expect(toggleSelectedId([3, 1, 2], 1)).toEqual([3, 2]);
  });
});
