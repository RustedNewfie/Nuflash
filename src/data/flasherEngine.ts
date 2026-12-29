import type {
  BackupRecord,
  ChipFamily,
  CorpusCase,
  FlashPlan,
  FlashSegment,
  ReaderDevice,
  ValidationResult,
} from '../types/nuflash';

export function formatHexOffset(value: number): string {
  return `0x${value.toString(16).toUpperCase().padStart(6, '0')}`;
}

export function formatBytes(bytes: number): string {
  if (bytes >= 1024 * 1024) {
    return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
  }
  if (bytes >= 1024) {
    return `${(bytes / 1024).toFixed(1)} KB`;
  }
  return `${bytes} B`;
}

export function chipLabel(chip: ChipFamily): string {
  switch (chip) {
    case 'esp32-c3':
      return 'ESP32-C3';
    case 'esp32-s3':
      return 'ESP32-S3';
    case 'esp32-s31':
      return 'ESP32-S31';
  }
}

export const FLASH_SECTOR_SIZE = 0x1000;
export const U32_MAX = 0xffff_ffff;
export const SUPPORTED_FLASH_SIZES = [
  1 * 1024 * 1024,
  2 * 1024 * 1024,
  4 * 1024 * 1024,
  8 * 1024 * 1024,
  16 * 1024 * 1024,
  32 * 1024 * 1024,
];

export const MAX_BACKUP_RECORDS = 50;

const WINDOWS_RESERVED_NAMES = new Set([
  'CON', 'PRN', 'AUX', 'NUL',
  'COM1', 'COM2', 'COM3', 'COM4', 'COM5', 'COM6', 'COM7', 'COM8', 'COM9',
  'LPT1', 'LPT2', 'LPT3', 'LPT4', 'LPT5', 'LPT6', 'LPT7', 'LPT8', 'LPT9',
]);

const FORBIDDEN_FILENAME_CHARS = new Set(['/', '\\', ':', '<', '>', '"', '|', '?', '*']);

export function validateSegmentFilename(filename: string): boolean {
  const trimmed = filename.trim();
  if (!trimmed || trimmed !== filename) return false;
  if (trimmed === '.' || trimmed === '..' || trimmed.endsWith('.')) return false;
  for (let i = 0; i < trimmed.length; i += 1) {
    const code = trimmed.charCodeAt(i);
    if (code < 0x20 || code === 0x7f || FORBIDDEN_FILENAME_CHARS.has(trimmed[i])) {
      return false;
    }
  }
  const stem = trimmed.split('.')[0]?.toUpperCase() ?? '';
  if (WINDOWS_RESERVED_NAMES.has(stem)) return false;
  return true;
}

export interface ParsedEspHeader {
  magic: number;
  segmentCount: number;
  chipId: number;
  detectedChip: ChipFamily | null;
}

export function parseEspImageHeader(bytes: Uint8Array):
  | { ok: true; header: ParsedEspHeader }
  | { ok: false; reason: string } {
  if (bytes.length < 24) {
    return { ok: false, reason: `File too short for ESP-IDF header (${bytes.length} < 24 bytes).` };
  }
  const magic = bytes[0];
  if (magic !== 0xe9) {
    return {
      ok: false,
      reason: `Invalid ESP-IDF magic byte (expected 0xE9, got 0x${magic.toString(16).toUpperCase().padStart(2, '0')}).`,
    };
  }
  const segmentCount = bytes[1];
  if (segmentCount === 0 || segmentCount > 16) {
    return {
      ok: false,
      reason: `Invalid ESP-IDF segment count (${segmentCount}; expected 1..=16).`,
    };
  }
  const chipId = bytes[12] | (bytes[13] << 8);
  const detectedChip: ChipFamily | null =
    chipId === 5 ? 'esp32-c3' : chipId === 9 ? 'esp32-s3' : null;
  return { ok: true, header: { magic, segmentCount, chipId, detectedChip } };
}

export function quoteShellArg(arg: string): string {
  if (/^[A-Za-z0-9_./:-]+$/.test(arg)) {
    return arg;
  }
  return `'${arg.replace(/'/g, "'\\''")}'`;
}

export function validateFlashPlan(plan: FlashPlan): ValidationResult {
  if (!plan.userAcceptedRisk) {
    return {
      valid: false,
      errorCode: 'RISK_NOT_ACCEPTED',
      message: 'Please confirm that flashing may brick the device and that you proceed at your own responsibility.',
    };
  }

  if (plan.chip !== plan.targetChip) {
    return {
      valid: false,
      errorCode: 'CHIP_MISMATCH',
      message: `Image targets ${chipLabel(plan.chip)}, but the selected reader uses ${chipLabel(plan.targetChip)}.`,
    };
  }

  if (!Number.isSafeInteger(plan.flashSizeBytes) || !SUPPORTED_FLASH_SIZES.includes(plan.flashSizeBytes)) {
    return {
      valid: false,
      errorCode: 'INVALID_FLASH_SIZE',
      message: `Unsupported SPI flash size: ${plan.flashSizeBytes} bytes.`,
    };
  }

  if (plan.verifyOnly && (plan.eraseBeforeWrite || plan.repairPartitions)) {
    return {
      valid: false,
      errorCode: 'CONFLICTING_OPTIONS',
      message: 'verifyOnly cannot be combined with eraseBeforeWrite or repairPartitions.',
    };
  }

  if (plan.segments.length === 0) {
    return {
      valid: false,
      errorCode: 'EMPTY_PLAN',
      message: 'No firmware segments are configured to write.',
    };
  }

  const sorted: FlashSegment[] = [...plan.segments].sort((a, b) => a.offset - b.offset);
  const seenLabels = new Set<string>();
  const seenFilenames = new Set<string>();

  for (let i = 0; i < sorted.length; i += 1) {
    const seg = sorted[i];
    if (!seg.label.trim()) {
      return {
        valid: false,
        errorCode: 'EMPTY_LABEL',
        message: 'Segment label must not be empty or whitespace-only.',
      };
    }
    if (!Number.isSafeInteger(seg.sizeBytes)) {
      return {
        valid: false,
        errorCode: 'INTEGER_OVERFLOW',
        message: `Segment "${seg.label}" has non-integer or out-of-range size.`,
      };
    }

    if (seg.sizeBytes <= 0) {
      return {
        valid: false,
        errorCode: 'ZERO_LENGTH',
        message: `Segment "${seg.label}" has zero length.`,
      };
    }

    if (!validateSegmentFilename(seg.filename)) {
      return {
        valid: false,
        errorCode: 'INVALID_FILENAME',
        message: `Segment "${seg.label}" has invalid filename "${seg.filename}".`,
      };
    }

    const normLabel = seg.label.trim().toLowerCase();
    if (seenLabels.has(normLabel)) {
      return {
        valid: false,
        errorCode: 'DUPLICATE_SEGMENT',
        message: `Duplicate segment label "${seg.label}" in flash plan.`,
      };
    }
    seenLabels.add(normLabel);

    const normFilename = seg.filename.toLowerCase();
    if (seenFilenames.has(normFilename)) {
      return {
        valid: false,
        errorCode: 'DUPLICATE_SEGMENT',
        message: `Duplicate segment filename "${seg.filename}" in flash plan.`,
      };
    }
    seenFilenames.add(normFilename);

    if (!Number.isSafeInteger(seg.offset) || seg.offset < 0) {
      return {
        valid: false,
        errorCode: 'INTEGER_OVERFLOW',
        message: `Segment "${seg.label}" has invalid or negative flash offset.`,
      };
    }

    const expectedBootloaderOffset = 0x0000;
    if (normLabel === 'bootloader' && seg.offset !== expectedBootloaderOffset) {
      return {
        valid: false,
        errorCode: 'CONFLICTING_OPTIONS',
        message: `Bootloader offset ${formatHexOffset(seg.offset)} does not match expected ${formatHexOffset(expectedBootloaderOffset)} for ${chipLabel(plan.targetChip)}.`,
      };
    }

    if (seg.offset % FLASH_SECTOR_SIZE !== 0) {
      return {
        valid: false,
        errorCode: 'MISALIGNED_OFFSET',
        message: `Segment "${seg.label}" offset ${formatHexOffset(seg.offset)} is not aligned to 0x001000 sector boundary.`,
      };
    }

    const end = seg.offset + seg.sizeBytes;
    if (!Number.isSafeInteger(end) || end > U32_MAX) {
      return {
        valid: false,
        errorCode: 'INTEGER_OVERFLOW',
        message: `Segment "${seg.label}" overflows 32-bit flash address space.`,
      };
    }

    if (end > plan.flashSizeBytes) {
      return {
        valid: false,
        errorCode: 'OUT_OF_BOUNDS',
        message: `Segment "${seg.label}" exceeds flash capacity (${formatHexOffset(end)} > ${formatHexOffset(plan.flashSizeBytes)}).`,
      };
    }

    if (i > 0) {
      const prev = sorted[i - 1];
      if (prev.offset + prev.sizeBytes > seg.offset) {
        return {
          valid: false,
          errorCode: 'OVERLAPPING_SEGMENTS',
          message: `Segment "${prev.label}" overlaps with "${seg.label}".`,
        };
      }
    }
  }

  return { valid: true };
}

export function computeEsptoolCommand(
  port: string,
  plan: FlashPlan,
): string {
  const chipFlag = plan.targetChip.replace('-', '');
  const subcommand = plan.verifyOnly ? 'verify_flash' : 'write_flash';
  const parts = [
    `esptool --chip ${chipFlag} --port ${quoteShellArg(port)} --baud ${plan.baudRate} ${subcommand}`,
  ];
  if (!plan.verifyOnly && plan.eraseBeforeWrite) {
    parts.push('--erase-all');
  }
  const sorted = [...plan.segments].sort((a, b) => a.offset - b.offset);
  for (const seg of sorted) {
    parts.push(`${formatHexOffset(seg.offset)} ${quoteShellArg(seg.filename)}`);
  }
  const notes: string[] = [];
  if (!plan.verifyOnly && plan.repairPartitions) {
    notes.push('repair=0x0,0x8000,0xE000');
  }
  if (!plan.verifyOnly && !plan.verifyAfterWrite) {
    notes.push('verify=skipped');
  } else if (!plan.verifyOnly && plan.verifyAfterWrite) {
    notes.push('verify=sha256');
  }
  return notes.length > 0 ? `${parts.join(' ')} # ${notes.join(', ')}` : parts.join(' ');
}

export function computeBackupCommand(
  port: string,
  device: ReaderDevice,
  scope: 'full' | 'partitions' | 'app0',
  baudRate: number,
  filename: string,
): string {
  const chipFlag = device.chip.replace('-', '');
  const { startOffset, lengthBytes } = getBackupRange(device.flashSizeMb, scope);
  return `esptool --chip ${chipFlag} --port ${quoteShellArg(port)} --baud ${baudRate} read-flash ${formatHexOffset(startOffset)} ${formatHexOffset(lengthBytes)} ${quoteShellArg(filename)}`;
}

export function getBackupRange(
  flashSizeMb: 4 | 8 | 16,
  scope: 'full' | 'partitions' | 'app0',
): { startOffset: number; lengthBytes: number; capped?: boolean } {
  const totalBytes = flashSizeMb * 1024 * 1024;
  if (scope === 'partitions') {
    return { startOffset: 0x0, lengthBytes: Math.min(0x10000, totalBytes) };
  }
  if (scope === 'app0') {
    const startOffset = 0x10000;
    const desired = 0x600000; // 6 MB app0 slot on 8 MB / 16 MB devices
    const maxLen = Math.max(0, totalBytes - startOffset);
    const lengthBytes = Math.min(desired, maxLen);
    return { startOffset, lengthBytes, capped: lengthBytes < desired };
  }
  return { startOffset: 0x0, lengthBytes: totalBytes };
}

/** Deterministic pseudo-SHA256 preview digest for simulated browser backups. */
export function deterministicPreviewHash(seed: string): string {
  let h1 = 0x811c9dc5;
  let h2 = 0x9e3779b9;
  for (let i = 0; i < seed.length; i += 1) {
    const ch = seed.charCodeAt(i);
    h1 ^= ch;
    h1 = Math.imul(h1, 0x01000193);
    h2 ^= ch + i;
    h2 = Math.imul(h2, 0x85ebca6b);
  }
  const blocks = Array.from({ length: 8 }, (_, idx) => {
    const mixed = Math.imul(h1 ^ (idx * 0x27d4eb2d), 0x165667b1) ^ (h2 >>> idx);
    return (mixed >>> 0).toString(16).padStart(8, '0');
  });
  return blocks.join('');
}

let backupSequence = 0;

function generateBackupId(deviceId: string): string {
  backupSequence += 1;
  const suffix =
    typeof globalThis.crypto?.randomUUID === 'function'
      ? globalThis.crypto.randomUUID().slice(0, 8)
      : `${backupSequence}`;
  return `${deviceId}-${Date.now()}-${backupSequence}-${suffix}`;
}

export function buildBackupRecord(
  device: ReaderDevice,
  scope: 'full' | 'partitions' | 'app0',
  nowIso: string,
): BackupRecord {
  const { startOffset, lengthBytes } = getBackupRange(device.flashSizeMb, scope);
  const stamp = nowIso.replace(/[:.]/g, '-').slice(0, 19);
  const filename = `${device.id}-${scope}-${stamp}.bin`;
  return {
    id: generateBackupId(device.id),
    deviceId: device.id,
    deviceName: device.name,
    chip: device.chip,
    scope,
    startOffset,
    lengthBytes,
    sha256: deterministicPreviewHash(
      `${device.id}:${scope}:${startOffset}:${lengthBytes}:${device.chip}:${filename}`,
    ),
    filename,
    createdAt: nowIso,
  };
}

export function evaluateCorpus(cases: CorpusCase[]): {
  total: number;
  passed: number;
  failed: number;
  results: Array<{ id: string; ok: boolean; expected: boolean; actual: boolean; message?: string }>;
} {
  const results = cases.map((c) => {
    const res = validateFlashPlan({
      chip: c.chip,
      targetChip: c.target_chip,
      flashSizeBytes: c.flash_size_bytes,
      baudRate: 921600,
      eraseBeforeWrite: c.erase_before_write ?? false,
      verifyAfterWrite: c.verify_after_write ?? true,
      repairPartitions: c.repair_partitions ?? false,
      verifyOnly: c.verify_only ?? false,
      userAcceptedRisk: c.user_accepted_risk,
      segments: c.segments.map((s) => ({
        label: s.label,
        offset: s.offset,
        sizeBytes: s.size_bytes,
        filename: s.filename,
      })),
    });
    const errorMatches = c.expected_error ? res.errorCode === c.expected_error : true;
    return {
      id: c.id,
      ok: res.valid === c.expect_valid && errorMatches,
      expected: c.expect_valid,
      actual: res.valid,
      message: c.expected_error && res.errorCode !== c.expected_error
        ? `Expected ${c.expected_error}, got ${res.errorCode ?? 'VALID'}`
        : res.message,
    };
  });

  const passed = results.filter((r) => r.ok).length;
  return {
    total: results.length,
    passed,
    failed: results.length - passed,
    results,
  };
}
