import { useCallback, useRef } from "react";

const EMPTY_TAG_SUGGESTIONS: string[] = [];
import type { Dispatch, SetStateAction, MouseEvent, ReactNode } from "react";
import type { DragControls } from "framer-motion";
import ClipboardItem from "../../features/clipboard/components/ClipboardItem";
import { isKeyboardSelectedItem } from "../../features/clipboard/lib/itemInteraction";
import { ByteLruCache, estimateStringBytes } from "../lib/lruCache";
import { toListPreviewEntry } from "../lib/previewText";
import { hasSensitiveTag } from "../lib/sensitiveTags";
import type { QuickPasteHint } from "../../features/clipboard/types";
import type { ClipboardEntry } from "../types";
import type { Locale } from "../types";
import type { AiDetail } from "./useAiActions";

interface UseClipboardItemRendererOptions {
  privacyProtection: boolean;
  revealedIds: Set<number>;
  isKeyboardMode: boolean;
  selectedItemId: number | null;
  /** First search result, shown as selected until a row is picked. */
  searchTopHitId: number | null;
  /** Entry shown in the wide layout's detail pane, if any. */
  detailFocusedId: number | null;
  splitActive: boolean;
  noteDraft: string | undefined;
  setNoteDraft: (note: string) => void;
  isWindowPinned: boolean;
  editingTagsId: number | null;
  editingNoteId: number | null;
  tagInput: string;
  allTags: string[];
  tagColors: Record<string, string>;
  theme: string;
  language: Locale;
  t: (key: string) => string;
  showSourceAppIcon: boolean;
  compactMode: boolean;
  richTextSnapshotPreview: boolean;
  sensitiveMaskPrefixVisible: number;
  sensitiveMaskSuffixVisible: number;
  sensitiveMaskEmailDomain: boolean;
  quickPasteHintsById: Record<number, QuickPasteHint>;
  processingAiId: number | null;
  aiEnabled: boolean;
  aiOptionsOpenId: number | null;
  setAiOptionsOpenId: Dispatch<SetStateAction<number | null>>;
  copyToClipboard: (
    id: number,
    content: string,
    contentType: string,
    pasteWithFormat?: boolean,
    isPinned?: boolean,
    tags?: string[],
    isOneTime?: boolean
  ) => Promise<void>;
  toggleOneTime: (event: MouseEvent, id: number, isOneTime: boolean) => void;
  /** Multi-select merge mode: row clicks toggle selection instead of pasting. */
  multiSelectMode: boolean;
  multiSelectedIds: ReadonlySet<number>;
  multiSelectOrderById: ReadonlyMap<number, number>;
  onToggleMultiSelect: (item: ClipboardEntry) => void;
  onEnterMultiSelect: (item: ClipboardEntry) => void;
  liteMode: boolean;
  selectItemByIndex: (index: number) => void;
  setRevealedIds: Dispatch<SetStateAction<Set<number>>>;
  openContent: (item: ClipboardEntry) => void;
  togglePin: (event: MouseEvent, id: number, isPinned: boolean) => void;
  toggleFavorite: (event: MouseEvent, id: number, isFavorite: boolean) => void;
  deleteEntry: (event: MouseEvent, id: number) => void;
  setEditingTagsId: Dispatch<SetStateAction<number | null>>;
  setEditingNoteId: Dispatch<SetStateAction<number | null>>;
  setTagInput: Dispatch<SetStateAction<string>>;
  handleUpdateTags: (id: number, tags: string[]) => void;
  handleUpdateNote: (id: number, note: string) => void;
  handleAIAction: (id: number, content: string, actionType: string) => void;
  handleAISupplement: (id: number, input: string) => void;
  aiDetails: Record<number, AiDetail>;
  applyAIResult: (id: number) => Promise<void>;
  discardAIResult: (id: number) => void;
}

type RenderItemContent = (
  item: ClipboardEntry,
  index: number,
  dragControls?: DragControls,
  disableLayout?: boolean
) => ReactNode;

type CopyTarget = Pick<ClipboardEntry, "id" | "content" | "content_type" | "is_pinned" | "tags" | "is_one_time">;

type CopyHandlerEntry = {
  handler: (withFormat?: boolean) => Promise<void> | undefined;
  /**
   * Target kept in the handler closure itself, for the two cases where the
   * LRU below cannot be relied on at click time: a single target larger
   * than the whole byte cap (never stored), and a backend-resolved media
   * row whose metadata-only target may be evicted while still mounted.
   * Null otherwise, so ordinary text content is pinned only by the LRU.
   */
  fallback: CopyTarget | null;
};

// Only the visible rows plus Virtuoso overscan can be clicked, so 500
// targets is already generous; the byte cap is what bounds the pinning
// that matters. A target holds a reference to the entry's content string,
// so without a byte cap every row ever rendered kept its full content
// resident after the entry left history — worst case a thousand image
// data URLs. 4 MiB estimated (2 bytes per code unit) still holds ~500
// ordinary list-length text targets, so the entry cap binds first there.
const COPY_TARGET_MAX_ENTRIES = 500;
const COPY_TARGET_MAX_BYTES = 4 * 1024 * 1024;

const copyTargetBytes = (target: CopyTarget): number =>
  128 +
  estimateStringBytes(target.content) +
  estimateStringBytes(target.content_type) +
  (target.tags?.reduce((sum, tag) => sum + estimateStringBytes(tag) + 32, 0) ?? 0);

// The backend reads these by id and the copy path blanks their content
// before invoking (see invokeContentFor), and plugin transforms only run
// on text types. Keeping an image's data URL in the target therefore
// bought nothing and pinned the largest strings in the app; store "" and
// let the id resolve it. id 0 has no backend row, so its content is the
// only source and is kept (counted against the byte cap).
const BACKEND_RESOLVED_CONTENT_TYPES = new Set(["image", "video", "file"]);

export const useClipboardItemRenderer = ({
  privacyProtection,
  revealedIds,
  isKeyboardMode,
  selectedItemId,
  searchTopHitId,
  detailFocusedId,
  splitActive,
  noteDraft,
  setNoteDraft,
  isWindowPinned,
  editingTagsId,
  editingNoteId,
  tagInput,
  allTags,
  tagColors,
  theme,
  language,
  t,
  showSourceAppIcon,
  compactMode,
  richTextSnapshotPreview,
  sensitiveMaskPrefixVisible,
  sensitiveMaskSuffixVisible,
  sensitiveMaskEmailDomain,
  quickPasteHintsById,
  processingAiId,
  aiEnabled,
  aiOptionsOpenId,
  setAiOptionsOpenId,
  copyToClipboard,
  toggleOneTime,
  multiSelectMode,
  multiSelectedIds,
  multiSelectOrderById,
  onToggleMultiSelect,
  onEnterMultiSelect,
  liteMode,
  selectItemByIndex,
  setRevealedIds,
  openContent,
  togglePin,
  toggleFavorite,
  deleteEntry,
  setEditingTagsId,
  setEditingNoteId,
  setTagInput,
  handleUpdateTags,
  handleUpdateNote,
  handleAIAction,
  handleAISupplement,
  aiDetails,
  applyAIResult,
  discardAIResult
}: UseClipboardItemRendererOptions): { renderItemContent: RenderItemContent } => {
  // ClipboardItem's memo comparator intentionally ignores callback identity,
  // so an inline onCopy closure would go stale whenever copyToClipboard
  // changes (paste/delete/move-to-top settings) without a compared prop
  // changing. Hand each row a stable per-id handler instead: it reads the
  // latest copyToClipboard and the latest entry snapshot for that id from
  // refs, so memo can skip the re-render and the click still uses fresh data.
  const copyToClipboardRef = useRef(copyToClipboard);
  copyToClipboardRef.current = copyToClipboard;
  const copyTargetsRef = useRef(
    new ByteLruCache<number, CopyTarget>({
      maxEntries: COPY_TARGET_MAX_ENTRIES,
      maxBytes: COPY_TARGET_MAX_BYTES,
      sizeOf: copyTargetBytes
    })
  );
  // Handlers are bounded on their own LRU rather than pruned in lockstep
  // with targets: an evicted handler is simply recreated on the row's next
  // render (ClipboardItem's memo comparator ignores callback identity),
  // and a mounted row keeps its closure either way.
  const copyHandlersRef = useRef(
    new ByteLruCache<number, CopyHandlerEntry>({
      maxEntries: COPY_TARGET_MAX_ENTRIES,
      maxBytes: COPY_TARGET_MAX_BYTES,
      sizeOf: (entry) => 64 + (entry.fallback ? copyTargetBytes(entry.fallback) : 0)
    })
  );
  const getOnCopy = useCallback((item: ClipboardEntry) => {
    const backendResolved = item.id !== 0 && BACKEND_RESOLVED_CONTENT_TYPES.has(item.content_type);
    const target: CopyTarget = {
      id: item.id,
      content: backendResolved ? "" : item.content,
      content_type: item.content_type,
      is_pinned: item.is_pinned,
      tags: item.tags,
      is_one_time: item.is_one_time
    };
    // Inserting on every render also promotes, so LRU eviction drops
    // off-screen rows first. False means this one target exceeds the
    // whole byte cap and was not stored.
    const stored = copyTargetsRef.current.set(item.id, target);

    let entry = copyHandlersRef.current.get(item.id);
    if (!entry) {
      const itemId = item.id;
      const created: CopyHandlerEntry = {
        fallback: null,
        handler: (withFormat?: boolean) => {
          const current = copyTargetsRef.current.get(itemId) ?? created.fallback;
          if (!current) return undefined;
          return copyToClipboardRef.current(
            current.id,
            current.content,
            current.content_type,
            withFormat,
            current.is_pinned,
            current.tags || [],
            !!current.is_one_time
          );
        }
      };
      entry = created;
    }

    if (!stored) {
      // Oversized single target: keep it only in this row's handler
      // closure and out of the handler cache, so the mounted row can
      // still copy it but nothing pins it after the row unmounts (the
      // next render recreates the handler with the then-current target).
      entry.fallback = target;
      copyHandlersRef.current.delete(item.id);
    } else {
      // Media targets are metadata-only, so keeping one as the fallback
      // costs almost nothing and a click still resolves by id even if
      // the target was evicted while the row stayed mounted. Text gets
      // no fallback: its content is pinned by the target LRU alone, and
      // an evicted text row keeps the old no-op-until-re-render behavior
      // rather than copying a blank through plugin transforms.
      entry.fallback = backendResolved ? target : null;
      // Re-insert to promote and re-account the fallback's bytes.
      copyHandlersRef.current.set(item.id, entry);
    }
    return entry.handler;
  }, []);

  const renderItemContent = useCallback(
    (item: ClipboardEntry, index: number, dragControls?: DragControls, disableLayout?: boolean) => {
      // With 隐藏隐私 off nothing is hidden, so there is nothing to reveal.
      const canReveal = privacyProtection && hasSensitiveTag(item.tags);
      const isSensitiveHidden = canReveal && !revealedIds.has(item.id);
      const isEditingTags = !splitActive && editingTagsId === item.id;
      const isEditingNote = !splitActive && editingNoteId === item.id;
      // The detail pane offers the same choice for the entry it shows.
      const aiDetail = splitActive && detailFocusedId === item.id ? undefined : aiDetails[item.id];
      const aiIdle = aiDetail && !aiDetail.processing && !isSensitiveHidden;

      return (
        <ClipboardItem
          id={`clipboard-item-${item.id}`}
          key={item.id}
          // Bounded preview for the row; copy/drag/AI closures below keep
          // using the original entry, so content is never truncated.
          item={toListPreviewEntry(item)}
          navigationIndex={index}
          isSelected={isKeyboardSelectedItem(item.id, selectedItemId, isKeyboardMode) || item.id === searchTopHitId}
          isDetailFocused={detailFocusedId === item.id}
          windowPinned={isWindowPinned}
          isSensitiveHidden={!!isSensitiveHidden}
          isRevealed={revealedIds.has(item.id)}
          canReveal={canReveal}
          isEditingTags={isEditingTags}
          isEditingNote={isEditingNote}
          noteDraft={isEditingNote ? noteDraft : undefined}
          onNoteDraftChange={setNoteDraft}
          tagInput={isEditingTags ? tagInput : ""}
          tagSuggestions={isEditingTags ? allTags : EMPTY_TAG_SUGGESTIONS}
          tagColors={tagColors}
          theme={theme}
          language={language}
          t={t}
          showSourceAppIcon={showSourceAppIcon}
          compactMode={compactMode}
          richTextSnapshotPreview={richTextSnapshotPreview}
          sensitiveMaskPrefixVisible={sensitiveMaskPrefixVisible}
          sensitiveMaskSuffixVisible={sensitiveMaskSuffixVisible}
          sensitiveMaskEmailDomain={sensitiveMaskEmailDomain}
          quickPasteHint={quickPasteHintsById[item.id]}
          onSelect={() => selectItemByIndex(index)}
          onCopy={getOnCopy(item)}
          onToggleReveal={(e) => {
            e.stopPropagation();
            setRevealedIds((prev) => {
              const next = new Set(prev);
              if (next.has(item.id)) next.delete(item.id);
              else next.add(item.id);
              return next;
            });
          }}
          onOpen={(e) => {
            e.stopPropagation();
            openContent(item);
          }}
          onTogglePin={(e) => togglePin(e, item.id, item.is_pinned)}
          onToggleFavorite={(e) => toggleFavorite(e, item.id, !!item.is_favorite)}
          onToggleOneTime={(e) => toggleOneTime(e, item.id, !!item.is_one_time)}
          multiSelectMode={multiSelectMode}
          multiSelected={multiSelectedIds.has(item.id)}
          multiSelectOrder={multiSelectOrderById.get(item.id)}
          onToggleMultiSelect={() => onToggleMultiSelect(item)}
          onEnterMultiSelect={() => onEnterMultiSelect(item)}
          liteMode={liteMode}
          onDelete={(e) => deleteEntry(e, item.id)}
          onToggleTagEditor={(e) => {
            e.stopPropagation();
            setEditingNoteId(null);
            if (editingTagsId === item.id) {
              setEditingTagsId(null);
            } else {
              setEditingTagsId(item.id);
              setTagInput("");
            }
          }}
          onToggleNoteEditor={(e) => {
            e.stopPropagation();
            setEditingTagsId(null);
            setTagInput("");
            if (editingNoteId === item.id) {
              setEditingNoteId(null);
            } else {
              setEditingNoteId(item.id);
            }
          }}
          onNoteSave={(note) => {
            handleUpdateNote(item.id, note);
            setEditingNoteId(null);
          }}
          onNoteEditCancel={() => setEditingNoteId(null)}
          onTagInput={setTagInput}
          onTagAdd={() => {
            const newTag = tagInput.trim();
            if (newTag && !item.tags?.includes(newTag)) {
              handleUpdateTags(item.id, [...(item.tags || []), newTag]);
            }
            setTagInput("");
            setEditingTagsId(null);
          }}
          onTagPick={(picked) => {
            const next = picked.trim();
            if (!next || item.tags?.includes(next)) return;
            handleUpdateTags(item.id, [...(item.tags || []), next]);
            setTagInput("");
            setEditingTagsId(null);
          }}
          onTagEditCancel={() => {
            setTagInput("");
            setEditingTagsId(null);
          }}
          onTagDelete={(tag) => {
            handleUpdateTags(item.id, item.tags ? item.tags.filter((t) => t !== tag) : []);
          }}
          // Per-item state, so a second request elsewhere keeps this spinner.
          isAIProcessing={aiDetail?.processing ?? processingAiId === item.id}
          aiEnabled={aiEnabled}
          aiOptionsOpen={aiOptionsOpenId === item.id}
          onAIOptionsToggle={() =>
            setAiOptionsOpenId((prev) => (prev === item.id ? null : item.id))
          }
          onAIAction={(actionType) => handleAIAction(item.id, item.content, actionType)}
          onInputSubmit={(input) => handleAISupplement(item.id, input)}
          aiQuestion={aiIdle ? aiDetail.question : undefined}
          aiPendingResult={aiIdle ? aiDetail.response : undefined}
          // A result from a cut-down long entry can only be copied, not applied.
          onAIApply={aiDetail?.truncated ? undefined : () => void applyAIResult(item.id)}
          onAIDiscard={() => discardAIResult(item.id)}
          dragControls={dragControls}
          disableLayout={disableLayout}
        />
      );
    },
    [
      privacyProtection,
      revealedIds,
      selectedItemId,
      searchTopHitId,
      detailFocusedId,
      splitActive,
      noteDraft,
      setNoteDraft,
      isKeyboardMode,
      isWindowPinned,
      editingTagsId,
      editingNoteId,
      tagInput,
      allTags,
      tagColors,
      theme,
      language,
      t,
      showSourceAppIcon,
      compactMode,
      richTextSnapshotPreview,
      sensitiveMaskPrefixVisible,
      sensitiveMaskSuffixVisible,
      sensitiveMaskEmailDomain,
      quickPasteHintsById,
      processingAiId,
      aiEnabled,
      aiOptionsOpenId,
      setAiOptionsOpenId,
      getOnCopy,
      toggleOneTime,
      multiSelectMode,
      multiSelectedIds,
      multiSelectOrderById,
      onToggleMultiSelect,
      onEnterMultiSelect,
      liteMode,
      selectItemByIndex,
      setRevealedIds,
      openContent,
      togglePin,
      toggleFavorite,
      deleteEntry,
      setEditingTagsId,
      setEditingNoteId,
      setTagInput,
      handleUpdateTags,
      handleUpdateNote,
      handleAIAction,
      handleAISupplement,
      aiDetails,
      applyAIResult,
      discardAIResult
    ]
  );

  return { renderItemContent };
};
