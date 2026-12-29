export type ChipFamily = 'esp32-c3' | 'esp32-s3' | 'esp32-s31';

export type BaudRate = 115200 | 460800 | 921600;

export type ThemeMode = 'paper-light' | 'obsidian-dark';

export type AppSection =
  | 'flash'
  | 'backup'
  | 'devices'
  | 'firmwares'
  | 'debug'
  | 'corpus'
  | 'settings'
  | 'about';

export interface FlashSegment {
  label: string;
  offset: number;
  sizeBytes: number;
  filename: string;
}

export interface ReaderDevice {
  id: string;
  name: string;
  manufacturer: string;
  chip: ChipFamily;
  flashSizeMb: 4 | 8 | 16;
  displaySpec: string;
  psram: string;
  usbPortHint: string;
  bootSequence: string;
  resetSequence: string;
  notes: string;
}

export interface FirmwareSpec {
  id: string;
  name: string;
  maintainer: string;
  repoUrl: string;
  channel: 'Stable' | 'Beta' | 'Community Fork' | 'Experimental';
  version: string;
  supportedChips: ChipFamily[];
  layoutMode: 'Split ESP-IDF' | 'Merged 0x0';
  defaultSegments: FlashSegment[];
  highlights: string;
  flashingSource: string;
  requiresPartitionRepairFromStock: boolean;
}

export interface FlashPlan {
  chip: ChipFamily;
  targetChip: ChipFamily;
  flashSizeBytes: number;
  baudRate: BaudRate;
  eraseBeforeWrite: boolean;
  verifyAfterWrite: boolean;
  repairPartitions: boolean;
  verifyOnly?: boolean;
  userAcceptedRisk: boolean;
  segments: FlashSegment[];
}

export type ValidationErrorCode =
  | 'RISK_NOT_ACCEPTED'
  | 'CHIP_MISMATCH'
  | 'INVALID_FLASH_SIZE'
  | 'EMPTY_PLAN'
  | 'EMPTY_LABEL'
  | 'ZERO_LENGTH'
  | 'INVALID_FILENAME'
  | 'MISALIGNED_OFFSET'
  | 'INTEGER_OVERFLOW'
  | 'OUT_OF_BOUNDS'
  | 'OVERLAPPING_SEGMENTS'
  | 'DUPLICATE_SEGMENT'
  | 'CONFLICTING_OPTIONS';

export interface ValidationResult {
  valid: boolean;
  errorCode?: ValidationErrorCode;
  message?: string;
}

export interface BackupRecord {
  id: string;
  deviceId: string;
  deviceName: string;
  chip: ChipFamily;
  scope: 'full' | 'partitions' | 'app0';
  startOffset: number;
  lengthBytes: number;
  sha256: string;
  filename: string;
  createdAt: string;
}

export interface CorpusSegment {
  label: string;
  offset: number;
  size_bytes: number;
  filename: string;
}

export interface CorpusCase {
  id: string;
  description: string;
  chip: ChipFamily;
  target_chip: ChipFamily;
  flash_size_bytes: number;
  user_accepted_risk: boolean;
  erase_before_write?: boolean;
  verify_after_write?: boolean;
  repair_partitions?: boolean;
  verify_only?: boolean;
  segments: CorpusSegment[];
  expect_valid: boolean;
  expected_error?: ValidationErrorCode;
}

export interface SpecReference {
  title: string;
  url: string;
  role: string;
}
