import type {
  AnnotationActionKindDto,
  ArchivedBookDto_Serialize,
  ArchivedGroupDto_Serialize,
  ArchivedItemDto_Serialize,
  BookAnchorDto_Serialize,
  BookDetailDto_Serialize,
  BookEvictionNoticeDto,
  BookEvictionReasonDto,
  BookLatestPositionDto_Serialize,
  BookMetadataOutput_Serialize,
  BookSummaryDto_Serialize,
  BookTagIndexEntryDto_Serialize,
  BookTagOutput_Serialize,
  BookTypeDto,
  ClientPlatformDto,
  ConflictInboxItemDto,
  CrossDeviceProgressPromptDto_Serialize,
  DeviceProgressSummaryDto_Serialize,
  EpubNavTargetDto,
  GroupOutput_Serialize,
  GroupTreeNodeDto_Serialize,
  LocationFixTriggerDto,
  PageTurnDirectionDto,
  PdfDestDto_Serialize,
  PersistedWorkspaceSelection,
  ReaderRenderModeDto,
  ServerDiscoveryDto,
  ServerSystemInfoDto,
  SyncConnectionStateDto_Serialize,
  SyncStatusDto_Serialize,
  TagDefinitionDto_Serialize,
  TagTreeNodeDto_Serialize,
  TagValueRuleDto,
  TelemetryEpubPointTargetDto,
  TelemetryEventInputDto_Deserialize,
  TelemetryInteractionEventKindDto,
  TelemetryNavigationLocatorDto_Deserialize,
  TelemetryPayloadDto_Deserialize,
  TelemetryPdfDestinationDto_Deserialize,
  UndefineTagStrategyDto,
  WorkspaceBindingDto,
} from "@shiro/ui-shared/api/bindings";

export type UUID = string;

export const RESERVED_TEMP_NAME_PREFIX = "__shiro_tmp_" as const;

export type BookFormatType = BookTypeDto;
export type Book = BookSummaryDto_Serialize;
export type BookMetadata = BookMetadataOutput_Serialize;

export interface DirtyBookMetadataPatch {
  readonly subtitle?: string | null | undefined;
  readonly authors?: readonly string[] | undefined;
  readonly publisher?: string | null | undefined;
  readonly published_date?: string | null | undefined;
  readonly language?: string | null | undefined;
  readonly description?: string | null | undefined;
  readonly identifier?: string | null | undefined;
}

export type BookGroup = GroupOutput_Serialize;
export type GroupTreeNode = GroupTreeNodeDto_Serialize;
export type ArchivedBook = ArchivedBookDto_Serialize;
export type ArchivedBookItem = Extract<ArchivedItemDto_Serialize, { kind: "book" }>;
export type ArchivedGroup = ArchivedGroupDto_Serialize;
export type ArchivedGroupItem = Extract<ArchivedItemDto_Serialize, { kind: "group" }>;
export type ArchivedItem = ArchivedItemDto_Serialize;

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

export type TagValueRule = TagValueRuleDto;
export type Tag = TagDefinitionDto_Serialize;
export type TagDefinitionInput = Omit<Tag, "created_at" | "updated_at">;
export type TagTreeNode = TagTreeNodeDto_Serialize;
export type BookTag = BookTagOutput_Serialize;
export type BookTagIndexEntry = BookTagIndexEntryDto_Serialize;
export type BookDetail = BookDetailDto_Serialize;

export type UndefineTagStrategy = UndefineTagStrategyDto;
export type WorkspaceBindingInfo = WorkspaceBindingDto;
export type WorkspaceSwitchTarget = WorkspaceBindingInfo | PersistedWorkspaceSelection;
export type SyncConnectionState = SyncConnectionStateDto_Serialize;
export type SyncStatusSnapshot = SyncStatusDto_Serialize;
export type ConflictInboxItem = ConflictInboxItemDto;
export type ClientPlatform = ClientPlatformDto;
export type BookEpubNavTarget = EpubNavTargetDto;
export type BookPdfDest = PdfDestDto_Serialize;
export type BookNavigationLocator = BookAnchorDto_Serialize<EpubNavTargetDto, PdfDestDto_Serialize>;
export type DeviceBookProgress = DeviceProgressSummaryDto_Serialize;
export type CrossDeviceProgressPrompt = CrossDeviceProgressPromptDto_Serialize;
export type BookLatestPosition = BookLatestPositionDto_Serialize;
export type ServerSystemInfo = ServerSystemInfoDto;
export type ServerDiscoveryInfo = ServerDiscoveryDto;

export interface SyncLoginInput {
  readonly serverUrl: string;
  readonly username: string;
  readonly password: string;
  readonly upgradeLocalWorkspace: boolean;
  readonly deviceModel?: string | undefined;
  readonly deviceAlias?: string | null | undefined;
}

export type ReaderRenderMode = ReaderRenderModeDto;
export type PageTurnDirection = PageTurnDirectionDto;
export type AnnotationActionKind = AnnotationActionKindDto;
export type LocationFixTrigger = LocationFixTriggerDto;
export type TelemetryEpubPointTarget = TelemetryEpubPointTargetDto;
export type TelemetryPdfDestination = TelemetryPdfDestinationDto_Deserialize;
export type TelemetryNavigationLocator = TelemetryNavigationLocatorDto_Deserialize;
export type TelemetryInteractionEventKind = TelemetryInteractionEventKindDto;
export type TelemetryPayload = TelemetryPayloadDto_Deserialize;
export type TelemetryEventInput = TelemetryEventInputDto_Deserialize;
export type BookEvictionReason = BookEvictionReasonDto;
export type BookEvictionNotice = BookEvictionNoticeDto;
