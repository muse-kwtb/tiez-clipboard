export interface ClipboardEntry {
  id: number;
  content_type: string;
  /**
   * Full content for text-like types, a filesystem path for file/video,
   * and a path or a `data:` URL for images. A data URL is resident for as
   * long as the entry is loaded, so list payloads should prefer a path /
   * thumbnail reference and fetch the original on demand.
   * List payloads may truncate long text (see content_truncated).
   */
  content: string;
  /** Rich-text markup; list payloads may truncate it (see html_truncated). */
  html_content?: string;
  source_app: string;
  source_app_path?: string;
  /** Legacy-compatible ordering timestamp; mirrors sort_at. */
  timestamp: number;
  /** Immutable first-capture/import time. */
  created_at?: number;
  /** Most recent paste/open time. */
  last_used_at?: number;
  /** Mutable list ordering key. */
  sort_at?: number;
  /** Short display text for list rows; not a copy source. */
  preview: string;
  is_pinned: boolean;
  is_favorite?: boolean;
  /** One-time paste: deleted after a successful paste. */
  is_one_time?: boolean;
  tags: string[];
  /** Free-text remark (not a category tag) */
  note?: string;
  questionCount?: number;
  use_count?: number;
  is_external?: boolean;
  pinned_order?: number;
  file_preview_exists?: boolean;
  /** True when `content` is a truncated list form; fetch the full entry before copy/edit. */
  content_truncated?: boolean;
  /** True when `html_content` is a truncated list form. */
  html_truncated?: boolean;
  /** Optional small thumbnail reference for image/video list rows. */
  thumbnail_path?: string;
}
