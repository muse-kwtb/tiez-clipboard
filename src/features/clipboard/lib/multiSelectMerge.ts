/**
 * Multi-select merge state, ported from QuickClipboard
 * (src/windows/main/utils/multiSelect.js, Apache-2.0; see
 * THIRD_PARTY_NOTICES.md). The backend re-checks the same rules before
 * pasting; this copy only drives the action bar's enabled state.
 */
import type { ClipboardEntry } from "../../../shared/types";

const TEXT_TYPES = new Set(["text", "code", "url", "link", "rich_text"]);
const MERGEABLE_TYPES = new Set([...TEXT_TYPES, "image", "file"]);

export type MergeBlockReason = "empty" | "unsupported" | "file_mixed" | null;

export interface SelectionMergeState {
  canMerge: boolean;
  reason: MergeBlockReason;
}

export function getSelectionMergeState(
  selected: Pick<ClipboardEntry, "content_type">[]
): SelectionMergeState {
  if (selected.length === 0) return { canMerge: false, reason: "empty" };
  const types = selected.map((entry) => entry.content_type);
  if (types.some((type) => !MERGEABLE_TYPES.has(type))) {
    return { canMerge: false, reason: "unsupported" };
  }
  const hasFile = types.includes("file");
  const hasNonFile = types.some((type) => type !== "file");
  if (hasFile && hasNonFile) return { canMerge: false, reason: "file_mixed" };
  return { canMerge: true, reason: null };
}

/** Toggle one id, keeping selection order (the merge order). */
export function toggleSelectedId(ids: number[], id: number): number[] {
  return ids.includes(id) ? ids.filter((value) => value !== id) : [...ids, id];
}
