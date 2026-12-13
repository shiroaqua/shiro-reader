export type UUID = string;

export const RESERVED_TEMP_NAME_PREFIX = "__shiro_tmp_" as const;

export type BookFormatType = "EPUB" | "PDF";

export interface Book {
  id: UUID;
  title: string;
  file_hash: string;
  book_type: BookFormatType;
  file_size: number;
  page_count: number;
  group_id: UUID | null;
  created_at: string;
  updated_at: string;
}

export interface BookMetadata {
  book_id: UUID;
  subtitle: string | null;
  authors: string[];
  publisher: string | null;
  published_date: string | null;
  language: string | null;
  description: string | null;
  identifier: string | null;
  book_type: string;
  file_size: number;
  created_at: string;
  updated_at: string;
}

export interface DirtyBookMetadataPatch {
  readonly subtitle?: string | null | undefined;
  readonly authors?: readonly string[] | undefined;
  readonly publisher?: string | null | undefined;
  readonly published_date?: string | null | undefined;
  readonly language?: string | null | undefined;
  readonly description?: string | null | undefined;
  readonly identifier?: string | null | undefined;
}

export interface BookGroup {
  id: UUID;
  name: string;
  parent_id: UUID | null;
  created_at: string;
  updated_at: string;
}

export interface GroupTreeNode extends BookGroup {
  children: GroupTreeNode[];
}

export interface ArchivedBook extends Book {
  archived_at: string;
}

export interface ArchivedBookItem extends ArchivedBook {
  kind: "book";
}

export interface ArchivedGroup {
  id: UUID;
  name: string;
  parent_id: UUID | null;
  created_at: string;
  updated_at: string;
  archived_at: string;
  child_group_count: number;
  book_count: number;
  preview_book_ids: UUID[];
}

export interface ArchivedGroupItem extends ArchivedGroup {
  kind: "group";
}

export type ArchivedItem = ArchivedBookItem | ArchivedGroupItem;

export type TagValueType =
  | "none"
  | "number"
  | "text"
  | "date"
  | "language"
  | "issn_isbn"
  | "clc"
  | "ddc"
  | "lcc";

export type TagValueRule =
  | { readonly kind: "flag_only" }
  | { readonly kind: "free_text" }
  | { readonly kind: "regex_constrained"; readonly pattern: string };

export interface Tag {
  id: UUID;
  name: string;
  parent_id: UUID | null;
  color: string;
  value_rule: TagValueRule;
  created_at: string;
  updated_at: string;
}

export type TagDefinitionInput = Omit<Tag, "created_at" | "updated_at">;

export interface TagTreeNode extends Tag {
  children: TagTreeNode[];
}

export interface BookTag {
  tag_id: UUID;
  value: string | null;
}

export interface BookTagIndexEntry {
  book_id: UUID;
  tags: BookTag[];
}

export interface BookDetail {
  title: string;
  file_hash: string;
  group_id: UUID | null;
  metadata: BookMetadata;
  tags: BookTag[];
}

export type UndefineTagStrategy = "CASCADE" | "PROMOTE";

export type WorkspaceBindingInfo =
  | { readonly mode: "unbound_local" }
  | {
      readonly mode: "bound_remote";
      readonly server_id: UUID;
      readonly user_id: UUID;
      readonly server_url: string;
    };

export type SyncConnectionState =
  | { readonly state: "offline_local_only" }
  | { readonly state: "connecting" }
  | { readonly state: "authenticating" }
  | { readonly state: "catching_up"; readonly target_seq: number | null }
  | { readonly state: "local_rebasing"; readonly target_seq: number }
  | {
      readonly state: "online_full_duplex";
      readonly active_reading: boolean;
      readonly clock_drift_paused: boolean;
    };

export interface SyncStatusSnapshot {
  readonly connection: SyncConnectionState;
}

export interface ConflictInboxItem {
  readonly command_id: UUID;
  readonly error_code: string;
  readonly detected_at: number;
}

export type ClientPlatform = "windows" | "linux" | "macos" | "android";

export type BookEpubNavTarget =
  | { readonly kind: "start" }
  | { readonly kind: "fragment"; readonly fragment: string }
  | { readonly kind: "cfi"; readonly cfi: string };

export type BookPdfDest =
  | { readonly kind: "page_only" }
  | {
      readonly kind: "xyz";
      readonly left: number | null;
      readonly top: number | null;
      readonly zoom: number | null;
      readonly normalized_top: number | null;
    }
  | {
      readonly kind: "fit_h";
      readonly top: number | null;
      readonly normalized_top: number | null;
    }
  | { readonly kind: "fit_page" };

export type BookNavigationLocator =
  | {
      readonly kind: "epub";
      readonly spine_index: number | null;
      readonly href: string;
      readonly target: BookEpubNavTarget;
    }
  | {
      readonly kind: "pdf";
      readonly page_index: number;
      readonly target: BookPdfDest;
    };

export interface DeviceBookProgress {
  readonly deviceId: UUID;
  readonly deviceModel: string;
  readonly deviceAlias: string | null;
  readonly platform: ClientPlatform;
  readonly updatedAt: string;
  readonly locator: BookNavigationLocator;
  readonly progression: number;
}

export interface CrossDeviceProgressPrompt {
  readonly bookId: UUID;
  readonly newerRemoteDevices: readonly DeviceBookProgress[];
}

export interface BookLatestPosition {
  readonly bookId: UUID;
  readonly updatedAt: string;
  readonly locator: BookNavigationLocator;
  readonly progression: number;
}

export interface ServerSystemInfo {
  readonly server_id: UUID;
  readonly protocol_version: number;
}

export interface ServerDiscoveryInfo {
  readonly serverUrl: string;
  readonly systemInfo: ServerSystemInfo;
}

export type ReaderRenderMode = "paginated" | "continuous_scroll" | "fixed_page";

export type PageTurnDirection = "forward" | "backward" | "jump";

export type AnnotationActionKind =
  | "add_bookmark"
  | "remove_bookmark"
  | "add_span"
  | "restyle_span"
  | "remove_span";

export type LocationFixTrigger = "session_start" | "significant_displacement";

export type TelemetryEpubPointTarget =
  | { readonly kind: "cfi"; readonly value: string }
  | { readonly kind: "unit_offset"; readonly value: number };

export type TelemetryPdfDestination =
  | { readonly kind: "page_only"; readonly page_index: number }
  | {
      readonly kind: "xyz";
      readonly page_index: number;
      readonly left: number | null;
      readonly top: number | null;
      readonly zoom: number | null;
    }
  | { readonly kind: "fit_h"; readonly page_index: number; readonly top: number | null }
  | { readonly kind: "fit_page"; readonly page_index: number };

export type TelemetryNavigationLocator =
  | {
      readonly format: "epub";
      readonly resource_path: string;
      readonly fragment: string | null;
      readonly target: TelemetryEpubPointTarget;
    }
  | { readonly format: "pdf"; readonly destination: TelemetryPdfDestination };

export type TelemetryInteractionEventKind =
  | { readonly event: "session_open" }
  | { readonly event: "session_close" }
  | { readonly event: "focus_gained" }
  | { readonly event: "focus_lost" }
  | {
      readonly event: "page_turn";
      readonly detail: { readonly direction: PageTurnDirection; readonly page_delta: number };
    }
  | { readonly event: "text_lookup" }
  | { readonly event: "text_copy" }
  | {
      readonly event: "annotation_action";
      readonly detail: { readonly action: AnnotationActionKind };
    };

export type TelemetryPayload =
  | {
      readonly stream: "progress_sample";
      readonly data: {
        readonly locator: TelemetryNavigationLocator;
        readonly chapter_index: number | null;
        readonly progression: number;
        readonly visible_start_offset: number | null;
        readonly visible_end_offset: number | null;
        readonly render_mode: ReaderRenderMode;
        readonly is_closing_flush: boolean;
      };
    }
  | { readonly stream: "interaction_event"; readonly data: { readonly kind: TelemetryInteractionEventKind } }
  | {
      readonly stream: "sensor_window";
      readonly data: {
        readonly window_duration_ms: number;
        readonly accel_mean_mps2: readonly [number, number, number];
        readonly accel_variance_mps2: readonly [number, number, number];
        readonly step_cadence_spm: number | null;
        readonly gravity_tilt_deg: readonly [number, number];
        readonly ambient_lux: number | null;
        readonly screen_orientation_deg: number;
        readonly screen_brightness_norm: number | null;
        readonly battery_level_pct: number | null;
        readonly battery_charging: boolean | null;
      };
    }
  | {
      readonly stream: "location_fix";
      readonly data: {
        readonly latitude_deg: number;
        readonly longitude_deg: number;
        readonly accuracy_m: number;
        readonly altitude_m: number | null;
        readonly trigger: LocationFixTrigger;
      };
    };

export interface TelemetryEventInput {
  readonly bookId: UUID;
  readonly sessionId: UUID;
  readonly monotonicMs: number;
  readonly payload: TelemetryPayload;
}

export type BookEvictionReason =
  | "effectively_archived"
  | "deleted"
  | "unsent_compacted"
  | "cas_rejected"
  | "checkpoint_removed"
  | "workspace_switched";

export interface BookEvictionNotice {
  readonly book_ids: readonly UUID[];
  readonly reason: BookEvictionReason;
}
