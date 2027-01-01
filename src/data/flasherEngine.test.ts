import test from 'node:test';
import assert from 'node:assert/strict';
import {
  FLASH_SECTOR_SIZE,
  MAX_BACKUP_RECORDS,
  SUPPORTED_FLASH_SIZES,
  U32_MAX,
  buildBackupRecord,
  chipLabel,
  computeBackupCommand,
  computeEsptoolCommand,
  deterministicPreviewHash,
  evaluateCorpus,
  formatBytes,
  formatHexOffset,
  getBackupRange,
  parseEspImageHeader,
  quoteShellArg,
  validateFlashPlan,
  validateSegmentFilename,
} from './flasherEngine';
import { APP_VERSION, DEFAULT_PARTITION_MAP, DEVICES, FIRMWARES } from './catalog';
import { LANGUAGES, isFallbackKey, isRtlLanguage, getStrings, type UiStrings } from '../i18n/languages';

test('catalog contains all 12 requested firmware repositories', () => {
  assert.equal(FIRMWARES.length, 12);
});

test('i18n contains exactly 44 languages, detects RTL locales, and exposes Round 3 keys', () => {
  assert.equal(LANGUAGES.length, 44);
  assert.equal(isRtlLanguage('ar'), true);
  assert.equal(isRtlLanguage('he'), true);
  assert.equal(isRtlLanguage('fa'), true);
  assert.equal(isRtlLanguage('en'), false);
  const de = getStrings('de');
  assert.equal(de.navFlash, 'Flashen');
  assert.ok(de.backupDigestHeader.length > 0);
  const en = getStrings('en');
  assert.match(en.backupDigestHeader, /simulated/i);
  assert.ok(en.backupDigestNote.length > 0);
  assert.ok(en.backupCappedWarning.length > 0);
});

test('MAX_BACKUP_RECORDS caps persisted backup history', () => {
  assert.equal(MAX_BACKUP_RECORDS, 50);
});

test('validateFlashPlan blocks unaccepted risk warning', () => {
  const res = validateFlashPlan({
    chip: 'esp32-c3',
    targetChip: 'esp32-c3',
    flashSizeBytes: 16 * 1024 * 1024,
    baudRate: 921600,
    eraseBeforeWrite: false,
    verifyAfterWrite: true,
    repairPartitions: false,
    userAcceptedRisk: false,
    segments: [{ label: 'app0', offset: 0x10000, sizeBytes: 1024, filename: 'fw.bin' }],
  });
  assert.equal(res.valid, false);
  assert.equal(res.errorCode, 'RISK_NOT_ACCEPTED');
});

test('validateFlashPlan blocks chip mismatch and overlapping segments', () => {
  const mismatch = validateFlashPlan({
    chip: 'esp32-c3',
    targetChip: 'esp32-s3',
    flashSizeBytes: 16 * 1024 * 1024,
    baudRate: 921600,
    eraseBeforeWrite: false,
    verifyAfterWrite: true,
    repairPartitions: false,
    userAcceptedRisk: true,
    segments: [{ label: 'app0', offset: 0x10000, sizeBytes: 1024, filename: 'fw.bin' }],
  });
  assert.equal(mismatch.valid, false);
  assert.equal(mismatch.errorCode, 'CHIP_MISMATCH');

  const overlap = validateFlashPlan({
    chip: 'esp32-c3',
    targetChip: 'esp32-c3',
    flashSizeBytes: 16 * 1024 * 1024,
    baudRate: 921600,
    eraseBeforeWrite: false,
    verifyAfterWrite: true,
    repairPartitions: false,
    userAcceptedRisk: true,
    segments: [
      { label: 'bootloader', offset: 0x0, sizeBytes: 0x9000, filename: 'boot.bin' },
      { label: 'partitions', offset: 0x8000, sizeBytes: 0x1000, filename: 'part.bin' },
    ],
  });
  assert.equal(overlap.valid, false);
  assert.equal(overlap.errorCode, 'OVERLAPPING_SEGMENTS');
});

test('validateFlashPlan rejects non-integer/negative offsets and sizes (R3-07)', () => {
  const base = {
    chip: 'esp32-c3' as const,
    targetChip: 'esp32-c3' as const,
    flashSizeBytes: 16 * 1024 * 1024,
    baudRate: 921600 as const,
    eraseBeforeWrite: false,
    verifyAfterWrite: true,
    repairPartitions: false,
    userAcceptedRisk: true,
  };

  for (const badOffset of [Number.NaN, Number.POSITIVE_INFINITY, -0x1000, 4096.5]) {
    const res = validateFlashPlan({
      ...base,
      segments: [{ label: 'app0', offset: badOffset, sizeBytes: 1024, filename: 'fw.bin' }],
    });
    assert.equal(res.valid, false, `Expected invalid for offset ${badOffset}`);
  }

  for (const badSize of [Number.NaN, Number.POSITIVE_INFINITY, -1, 1024.25]) {
    const res = validateFlashPlan({
      ...base,
      segments: [{ label: 'app0', offset: 0x10000, sizeBytes: badSize, filename: 'fw.bin' }],
    });
    assert.equal(res.valid, false, `Expected invalid for size ${badSize}`);
  }
});

test('validateFlashPlan rejects duplicate segment labels and filenames (R3-07)', () => {
  const base = {
    chip: 'esp32-c3' as const,
    targetChip: 'esp32-c3' as const,
    flashSizeBytes: 16 * 1024 * 1024,
    baudRate: 921600 as const,
    eraseBeforeWrite: false,
    verifyAfterWrite: true,
    repairPartitions: false,
    userAcceptedRisk: true,
  };

  const dupLabel = validateFlashPlan({
    ...base,
    segments: [
      { label: 'app0', offset: 0x10000, sizeBytes: 0x1000, filename: 'a.bin' },
      { label: 'APP0', offset: 0x20000, sizeBytes: 0x1000, filename: 'b.bin' },
    ],
  });
  assert.equal(dupLabel.valid, false);
  assert.equal(dupLabel.errorCode, 'DUPLICATE_SEGMENT');

  const dupFile = validateFlashPlan({
    ...base,
    segments: [
      { label: 'app0', offset: 0x10000, sizeBytes: 0x1000, filename: 'same.bin' },
      { label: 'app1', offset: 0x20000, sizeBytes: 0x1000, filename: 'SAME.BIN' },
    ],
  });
  assert.equal(dupFile.valid, false);
  assert.equal(dupFile.errorCode, 'DUPLICATE_SEGMENT');
});

test('validateSegmentFilename enforces Rust parity (R3-06)', () => {
  assert.equal(validateSegmentFilename('firmware..v2.bin'), true);
  assert.equal(validateSegmentFilename('xteink-c3-app0.bin'), true);
  assert.equal(validateSegmentFilename(''), false);
  assert.equal(validateSegmentFilename('.'), false);
  assert.equal(validateSegmentFilename('..'), false);
  assert.equal(validateSegmentFilename('dir/fw.bin'), false);
  assert.equal(validateSegmentFilename('dir\\fw.bin'), false);
  assert.equal(validateSegmentFilename('C:fw.bin'), false);
  assert.equal(validateSegmentFilename('CON.bin'), false);
  assert.equal(validateSegmentFilename('nul'), false);
  assert.equal(validateSegmentFilename('COM1.bin'), false);
  assert.equal(validateSegmentFilename('firmware.'), false);
  for (const ch of ['<', '>', '"', '|', '?', '*', '\x7f', '\x01']) {
    assert.equal(validateSegmentFilename(`bad${ch}name.bin`), false, `Expected reject for ${JSON.stringify(ch)}`);
  }
});

test('parseEspImageHeader validates magic, segment count, and chip ID (R3-03)', () => {
  const makeHeader = (magic: number, segCount: number, chipId: number) => {
    const buf = new Uint8Array(24);
    buf[0] = magic;
    buf[1] = segCount;
    buf[12] = chipId & 0xff;
    buf[13] = (chipId >> 8) & 0xff;
    return buf;
  };

  const c3 = parseEspImageHeader(makeHeader(0xe9, 3, 5));
  assert.equal(c3.ok, true);
  if (c3.ok) {
    assert.equal(c3.header.detectedChip, 'esp32-c3');
    assert.equal(c3.header.segmentCount, 3);
  }

  const s3 = parseEspImageHeader(makeHeader(0xe9, 4, 9));
  assert.equal(s3.ok, true);
  if (s3.ok) {
    assert.equal(s3.header.detectedChip, 'esp32-s3');
  }

  assert.equal(parseEspImageHeader(new Uint8Array(10)).ok, false);
  assert.equal(parseEspImageHeader(makeHeader(0xaa, 3, 5)).ok, false);
  assert.equal(parseEspImageHeader(makeHeader(0xe9, 0, 5)).ok, false);
  assert.equal(parseEspImageHeader(makeHeader(0xe9, 17, 5)).ok, false);
  const unknown = parseEspImageHeader(makeHeader(0xe9, 2, 0));
  assert.equal(unknown.ok, true);
  if (unknown.ok) {
    assert.equal(unknown.header.detectedChip, null);
  }
});

test('getBackupRange clamps app0 for 4 MB flash devices (R3-09)', () => {
  const app4 = getBackupRange(4, 'app0');
  assert.equal(app4.startOffset, 0x10000);
  assert.equal(app4.lengthBytes, 0x3f0000);
  assert.equal(app4.capped, true);

  const app16 = getBackupRange(16, 'app0');
  assert.equal(app16.startOffset, 0x10000);
  assert.equal(app16.lengthBytes, 0x600000);
  assert.equal(app16.capped, false);
});

test('quoteShellArg and esptool command builders handle spaces and quotes safely (R3-08)', () => {
  assert.equal(quoteShellArg('/dev/ttyACM0'), '/dev/ttyACM0');
  assert.equal(quoteShellArg('my firmware.bin'), "'my firmware.bin'");
  assert.equal(quoteShellArg("bob's.bin"), "'bob'\\''s.bin'");

  assert.equal(formatHexOffset(0x10000), '0x010000');
  assert.equal(formatBytes(16 * 1024 * 1024), '16.00 MB');

  const range = getBackupRange(16, 'full');
  assert.equal(range.startOffset, 0);
  assert.equal(range.lengthBytes, 0x1000000);

  const cmd = computeEsptoolCommand('/dev/ttyACM0', {
    chip: 'esp32-c3',
    targetChip: 'esp32-c3',
    flashSizeBytes: 16 * 1024 * 1024,
    baudRate: 921600,
    eraseBeforeWrite: true,
    verifyAfterWrite: true,
    repairPartitions: false,
    userAcceptedRisk: true,
    segments: [{ label: 'app0', offset: 0x10000, sizeBytes: 2048, filename: 'my app.bin' }],
  });
  assert.match(cmd, /--chip esp32c3/);
  assert.match(cmd, /--erase-all/);
  assert.match(cmd, /0x010000 'my app\.bin'/);

  const backupCmd = computeBackupCommand('/dev/cu.usb modem1', DEVICES[0], 'full', 921600, 'dump file.bin');
  assert.match(backupCmd, /--port '\/dev\/cu\.usb modem1'/);
  assert.match(backupCmd, /read-flash 0x000000 0x1000000 'dump file\.bin'/);
});

test('validateFlashPlan rejects verifyOnly conflicts, blank labels, and non-integer flash size (R4-11, R4-14)', () => {
  const base = {
    chip: 'esp32-c3' as const,
    targetChip: 'esp32-c3' as const,
    flashSizeBytes: 16 * 1024 * 1024,
    baudRate: 921600 as const,
    eraseBeforeWrite: false,
    verifyAfterWrite: true,
    repairPartitions: false,
    userAcceptedRisk: true,
    segments: [{ label: 'app0', offset: 0x10000, sizeBytes: 4096, filename: 'fw.bin' }],
  };

  assert.equal(
    validateFlashPlan({ ...base, verifyOnly: true, eraseBeforeWrite: true }).errorCode,
    'CONFLICTING_OPTIONS',
  );
  assert.equal(
    validateFlashPlan({ ...base, verifyOnly: true, repairPartitions: true }).errorCode,
    'CONFLICTING_OPTIONS',
  );
  assert.equal(validateFlashPlan({ ...base, verifyOnly: true }).valid, true);
  assert.equal(
    validateFlashPlan({
      ...base,
      segments: [{ label: '   ', offset: 0x10000, sizeBytes: 4096, filename: 'fw.bin' }],
    }).errorCode,
    'EMPTY_LABEL',
  );
  assert.equal(
    validateFlashPlan({ ...base, flashSizeBytes: Number.NaN }).errorCode,
    'INVALID_FLASH_SIZE',
  );
});

test('deterministicPreviewHash and buildBackupRecord produce deterministic distinct digests and unique IDs (R4-23)', () => {
  const h1 = deterministicPreviewHash('seed-a');
  const h2 = deterministicPreviewHash('seed-a');
  const h3 = deterministicPreviewHash('seed-b');
  assert.equal(h1.length, 64);
  assert.equal(h1, h2);
  assert.notEqual(h1, h3);

  const nowIso = '2026-12-29T12:00:00.000Z';
  const rFull = buildBackupRecord(DEVICES[0], 'full', nowIso);
  const rFull2 = buildBackupRecord(DEVICES[0], 'full', nowIso);
  const rPart = buildBackupRecord(DEVICES[0], 'partitions', nowIso);
  assert.notEqual(rFull.id, rFull2.id);
  assert.notEqual(rFull.sha256, rPart.sha256);
});

test('computeEsptoolCommand emits verify_flash and accurate flag comments (U5-10)', () => {
  const base = {
    chip: 'esp32-s3' as const,
    targetChip: 'esp32-s3' as const,
    flashSizeBytes: 16 * 1024 * 1024,
    baudRate: 460800 as const,
    eraseBeforeWrite: false,
    verifyAfterWrite: true,
    repairPartitions: false,
    userAcceptedRisk: true,
    segments: [
      { label: 'app0', offset: 0x10000, sizeBytes: 4096, filename: 'app.bin' },
      { label: 'boot', offset: 0x0, sizeBytes: 4096, filename: 'boot.bin' },
    ],
  };

  const verifyOnlyCmd = computeEsptoolCommand('/dev/ttyACM0', {
    ...base,
    verifyOnly: true,
    eraseBeforeWrite: true,
    repairPartitions: true,
  });
  assert.match(verifyOnlyCmd, /verify_flash/);
  assert.doesNotMatch(verifyOnlyCmd, /--erase-all/);
  assert.doesNotMatch(verifyOnlyCmd, /repair=/);
  assert.ok(verifyOnlyCmd.indexOf('0x000000 boot.bin') < verifyOnlyCmd.indexOf('0x010000 app.bin'));

  const repairNoVerifyCmd = computeEsptoolCommand('/dev/ttyACM0', {
    ...base,
    repairPartitions: true,
    verifyAfterWrite: false,
  });
  assert.match(repairNoVerifyCmd, /write_flash/);
  assert.match(repairNoVerifyCmd, /# repair=0x0,0x8000,0xE000, verify=skipped$/);

  const verifyCmd = computeEsptoolCommand('/dev/ttyACM0', base);
  assert.match(verifyCmd, /# verify=sha256$/);
});

test('all 44 languages define complete non-empty UiStrings without English fallback', () => {
  assert.equal(LANGUAGES.length, 44);
  const enKeys = Object.keys(getStrings('en')) as Array<keyof UiStrings>;
  assert.ok(enKeys.length >= 118);

  for (const lang of LANGUAGES) {
    const localized = getStrings(lang.code);
    for (const key of enKeys) {
      assert.equal(
        isFallbackKey(lang.code, key),
        false,
        `Locale "${lang.code}" is missing override for key "${key}"`,
      );
      assert.ok(
        localized[key].trim().length > 0,
        `Locale "${lang.code}" has empty value for key "${key}"`,
      );
    }
  }

  assert.equal(isFallbackKey('zz-UNKNOWN', 'warningBody'), true);
});

test('catalog invariants: unique IDs, HTTPS URLs, sector-aligned DEFAULT_PARTITION_MAP, and APP_VERSION', () => {
  assert.match(APP_VERSION, /^\d+\.\d+\.\d+(-[a-z0-9.-]+)?$/);
  assert.equal(DEVICES.length, 12);
  assert.equal(new Set(DEVICES.map((d) => d.id)).size, DEVICES.length);
  for (const device of DEVICES) {
    assert.ok(SUPPORTED_FLASH_SIZES.includes(device.flashSizeMb * 1024 * 1024), device.id);
    assert.ok(['esp32-c3', 'esp32-s3', 'esp32-s31'].includes(device.chip), device.id);
  }

  assert.equal(new Set(FIRMWARES.map((f) => f.id)).size, FIRMWARES.length);
  for (const fw of FIRMWARES) {
    assert.ok(fw.repoUrl.startsWith('https://'), fw.id);
    assert.ok(fw.supportedChips.length > 0, fw.id);
    for (const seg of fw.defaultSegments) {
      assert.equal(seg.offset % FLASH_SECTOR_SIZE, 0, `${fw.id}:${seg.label}`);
      assert.ok(validateSegmentFilename(seg.filename), `${fw.id}:${seg.filename}`);
    }
  }

  let prevEnd = 0;
  const flash16Mb = 16 * 1024 * 1024;
  for (const part of DEFAULT_PARTITION_MAP) {
    const offset = Number.parseInt(part.offset, 16);
    const size = Number.parseInt(part.size.split(' ')[0] ?? '', 16);
    assert.equal(offset % FLASH_SECTOR_SIZE, 0, `${part.name} offset aligned`);
    assert.equal(size % FLASH_SECTOR_SIZE, 0, `${part.name} size aligned`);
    assert.ok(size > 0, `${part.name} size > 0`);
    assert.ok(offset >= prevEnd, `${part.name} non-overlapping`);
    assert.ok(offset + size <= flash16Mb, `${part.name} within 16 MB`);
    prevEnd = offset + size;
  }
});

test('chipLabel, formatBytes, formatHexOffset, and backup ranges cover all branches', () => {
  assert.equal(chipLabel('esp32-c3'), 'ESP32-C3');
  assert.equal(chipLabel('esp32-s3'), 'ESP32-S3');
  assert.equal(chipLabel('esp32-s31'), 'ESP32-S31');

  assert.equal(formatBytes(0), '0 B');
  assert.equal(formatBytes(512), '512 B');
  assert.equal(formatBytes(1024), '1.0 KB');
  assert.equal(formatBytes(2048), '2.0 KB');
  assert.equal(formatBytes(1024 * 1024), '1.00 MB');

  assert.equal(formatHexOffset(0), '0x000000');
  assert.equal(formatHexOffset(0x8000), '0x008000');
  assert.equal(formatHexOffset(0x1000000), '0x1000000');

  assert.deepEqual(getBackupRange(4, 'partitions'), { startOffset: 0, lengthBytes: 0x10000 });
  assert.deepEqual(getBackupRange(8, 'partitions'), { startOffset: 0, lengthBytes: 0x10000 });
  assert.deepEqual(getBackupRange(8, 'app0'), { startOffset: 0x10000, lengthBytes: 0x600000, capped: false });

  const device4mb = DEVICES.find((d) => d.flashSizeMb === 4);
  assert.ok(device4mb);
  const clamped = buildBackupRecord(device4mb, 'app0', '2026-12-29T12:00:00.000Z');
  assert.equal(clamped.startOffset, 0x10000);
  assert.equal(clamped.lengthBytes, 0x3f0000);
});

test('validateFlashPlan covers EMPTY_PLAN, ZERO_LENGTH, MISALIGNED_OFFSET, OUT_OF_BOUNDS, bootloader offset, and U32 overflow', () => {
  const base = {
    chip: 'esp32-c3' as const,
    targetChip: 'esp32-c3' as const,
    flashSizeBytes: 16 * 1024 * 1024,
    baudRate: 460800 as const,
    eraseBeforeWrite: false,
    verifyAfterWrite: true,
    repairPartitions: false,
    userAcceptedRisk: true,
  };

  assert.equal(validateFlashPlan({ ...base, segments: [] }).errorCode, 'EMPTY_PLAN');
  assert.equal(
    validateFlashPlan({
      ...base,
      segments: [{ label: 'app0', offset: 0x10000, sizeBytes: 0, filename: 'app.bin' }],
    }).errorCode,
    'ZERO_LENGTH',
  );
  assert.equal(
    validateFlashPlan({
      ...base,
      segments: [{ label: 'app0', offset: 0x10001, sizeBytes: 4096, filename: 'app.bin' }],
    }).errorCode,
    'MISALIGNED_OFFSET',
  );
  assert.equal(
    validateFlashPlan({
      ...base,
      segments: [{ label: 'app0', offset: 0xff0000, sizeBytes: 0x20000, filename: 'app.bin' }],
    }).errorCode,
    'OUT_OF_BOUNDS',
  );
  assert.equal(
    validateFlashPlan({
      ...base,
      segments: [{ label: 'bootloader', offset: 0x1000, sizeBytes: 4096, filename: 'boot.bin' }],
    }).errorCode,
    'CONFLICTING_OPTIONS',
  );
  assert.equal(
    validateFlashPlan({
      ...base,
      segments: [{ label: 'app0', offset: U32_MAX - 0xfff, sizeBytes: 0x2000, filename: 'app.bin' }],
    }).errorCode,
    'INTEGER_OVERFLOW',
  );
});

test('evaluateCorpus reports mismatched expected_error clearly', () => {
  const report = evaluateCorpus([
    {
      id: 'mismatch-case',
      description: 'Verifies evaluateCorpus reports mismatched expected_error',
      chip: 'esp32-c3',
      target_chip: 'esp32-c3',
      flash_size_bytes: 16 * 1024 * 1024,
      user_accepted_risk: false,
      expect_valid: false,
      expected_error: 'CHIP_MISMATCH',
      segments: [{ label: 'app0', offset: 0x10000, size_bytes: 4096, filename: 'app.bin' }],
    },
  ]);
  assert.equal(report.total, 1);
  assert.equal(report.passed, 0);
  assert.equal(report.failed, 1);
  assert.match(report.results[0]?.message ?? '', /Expected CHIP_MISMATCH, got RISK_NOT_ACCEPTED/);
});


