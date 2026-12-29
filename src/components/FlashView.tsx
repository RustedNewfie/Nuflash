import {
  AlertTriangle,
  Archive,
  CheckCircle2,
  ChevronDown,
  Cpu,
  HardDriveUpload,
  Info,
  Loader2,
  RotateCcw,
  ShieldCheck,
  Square,
  Terminal,
  Upload,
} from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { APP_VERSION, DEVICES, FIRMWARES } from '../data/catalog';
import {
  chipLabel,
  computeEsptoolCommand,
  formatBytes,
  formatHexOffset,
  parseEspImageHeader,
  validateFlashPlan,
} from '../data/flasherEngine';
import { isFallbackKey, type UiStrings } from '../i18n/languages';
import type { BaudRate, ChipFamily, FlashSegment } from '../types/nuflash';
import { InfoTooltip } from './InfoTooltip';

interface FlashViewProps {
  t: UiStrings;
  language: string;
  tooltipsEnabled: boolean;
  defaultBaudRate: BaudRate;
  defaultVerify: boolean;
  serialPort: string;
  onChangeSerialPort: (port: string) => void;
  selectedDeviceId: string;
  onSelectDevice: (id: string) => void;
  selectedFirmwareId: string;
  onSelectFirmware: (id: string) => void;
  onOpenBackup: () => void;
}

interface CustomBinaryMeta {
  name: string;
  size: number;
  detectedChip: ChipFamily | null;
  chipId: number | null;
  headerError: string | null;
}

export function FlashView({
  t,
  language,
  tooltipsEnabled,
  defaultBaudRate,
  defaultVerify,
  serialPort,
  onChangeSerialPort,
  selectedDeviceId,
  onSelectDevice,
  selectedFirmwareId,
  onSelectFirmware,
  onOpenBackup,
}: FlashViewProps) {
  const [baudRate, setBaudRate] = useState<BaudRate>(defaultBaudRate);
  const [eraseBeforeWrite, setEraseBeforeWrite] = useState<boolean>(false);
  const [verifyAfterWrite, setVerifyAfterWrite] = useState<boolean>(defaultVerify);
  const [repairPartitions, setRepairPartitions] = useState<boolean>(false);
  const [verifyOnly, setVerifyOnly] = useState<boolean>(false);
  const [acceptedRisk, setAcceptedRisk] = useState<boolean>(false);
  const [customFile, setCustomFile] = useState<CustomBinaryMeta | null>(null);

  const [status, setStatus] = useState<'idle' | 'running' | 'done' | 'error'>('idle');
  const [progress, setProgress] = useState<number>(0);
  const [logs, setLogs] = useState<string[]>([]);
  const timerRef = useRef<number | null>(null);
  const fileReadIdRef = useRef<number>(0);

  useEffect(() => {
    setBaudRate(defaultBaudRate);
  }, [defaultBaudRate]);

  useEffect(() => {
    setVerifyAfterWrite(defaultVerify);
  }, [defaultVerify]);

  useEffect(() => {
    return () => {
      fileReadIdRef.current += 1;
      if (timerRef.current !== null) {
        window.clearInterval(timerRef.current);
      }
    };
  }, []);

  const device = useMemo(
    () => DEVICES.find((d) => d.id === selectedDeviceId) ?? DEVICES[0],
    [selectedDeviceId],
  );

  const firmware = useMemo(
    () => FIRMWARES.find((f) => f.id === selectedFirmwareId) ?? FIRMWARES[0],
    [selectedFirmwareId],
  );

  const segments: FlashSegment[] = useMemo(() => {
    if (customFile) {
      return [
        {
          label: 'merged',
          offset: 0x0,
          sizeBytes: customFile.size,
          filename: customFile.name,
        },
      ];
    }
    return firmware.defaultSegments;
  }, [customFile, firmware]);

  const effectiveImageChip = useMemo(() => {
    if (customFile) {
      return customFile.detectedChip ?? device.chip;
    }
    return firmware.supportedChips.includes(device.chip)
      ? device.chip
      : firmware.supportedChips[0];
  }, [customFile, firmware, device.chip]);

  const plan = useMemo(
    () => ({
      chip: effectiveImageChip,
      targetChip: device.chip,
      flashSizeBytes: device.flashSizeMb * 1024 * 1024,
      baudRate,
      eraseBeforeWrite,
      verifyAfterWrite,
      repairPartitions,
      verifyOnly,
      userAcceptedRisk: acceptedRisk,
      segments,
    }),
    [
      effectiveImageChip,
      device,
      baudRate,
      eraseBeforeWrite,
      verifyAfterWrite,
      repairPartitions,
      verifyOnly,
      acceptedRisk,
      segments,
    ],
  );

  const validation = useMemo(() => validateFlashPlan(plan), [plan]);
  const commandPreview = useMemo(
    () => computeEsptoolCommand(serialPort, plan),
    [serialPort, plan],
  );

  const customFileProblem = useMemo(() => {
    if (!customFile) return null;
    if (customFile.size <= 0) {
      return 'Selected binary file is empty (0 bytes) and cannot be flashed.';
    }
    if (customFile.headerError) {
      return `Invalid ESP-IDF image header: ${customFile.headerError}`;
    }
    if (customFile.detectedChip === null) {
      const idSuffix = customFile.chipId !== null ? ` (chip ID ${customFile.chipId})` : '';
      return `Uploaded binary uses an unrecognized ROM chip ID${idSuffix} for ${device.name} (${chipLabel(device.chip)}).`;
    }
    if (customFile.detectedChip !== device.chip) {
      return `Chip mismatch: uploaded binary targets ${chipLabel(customFile.detectedChip)}, while ${device.name} uses ${chipLabel(device.chip)}.`;
    }
    return null;
  }, [customFile, device]);

  const compatible = customFile
    ? customFileProblem === null
    : firmware.supportedChips.includes(device.chip);

  const isRunning = status === 'running';
  const hasHardSafetyBlock =
    !compatible ||
    (!validation.valid && validation.errorCode !== undefined && validation.errorCode !== 'RISK_NOT_ACCEPTED');
  const isAwaitingRisk = !hasHardSafetyBlock && !acceptedRisk;

  function clearTimer() {
    if (timerRef.current !== null) {
      window.clearInterval(timerRef.current);
      timerRef.current = null;
    }
  }

  function startFlashSimulation() {
    if (customFileProblem) {
      setStatus('error');
      setLogs([`[BLOCKED] ${customFileProblem}`]);
      return;
    }
    if (!validation.valid) {
      setStatus('error');
      setLogs([`[BLOCKED] ${validation.message ?? 'Validation failed.'}`]);
      return;
    }

    clearTimer();
    setStatus('running');
    setProgress(4);

    const orderedSegments = [...segments].sort((a, b) => a.offset - b.offset);
    const steps = verifyOnly
      ? [
          `[INFO] Nuflash v${APP_VERSION} (preview simulation — no hardware modified)`,
          `[PORT] Opening ${serialPort} at ${baudRate} baud...`,
          `[SYNC] ROM bootloader synced — detected ${chipLabel(device.chip)} (${device.flashSizeMb} MB SPI flash)`,
          ...orderedSegments.map(
            (seg) =>
              `[VERIFY] Comparing ${seg.filename} (${formatBytes(seg.sizeBytes)}) at ${formatHexOffset(seg.offset)}...`,
          ),
          '[VERIFY] Read-back SHA-256 verification passed for all segments (no bytes written).',
        ]
      : [
          `[INFO] Nuflash v${APP_VERSION} (preview simulation — no hardware modified)`,
          `[PORT] Opening ${serialPort} at ${baudRate} baud...`,
          `[SYNC] ROM bootloader synced — detected ${chipLabel(device.chip)} (${device.flashSizeMb} MB SPI flash)`,
          eraseBeforeWrite
            ? '[ERASE] Full flash erase completed across chip sectors.'
            : '[INFO] Skipping full erase; erasing only target segment sectors.',
          repairPartitions
            ? '[REPAIR] Rewriting bootloader (0x000000), partition table (0x008000), and otadata (0x00E000).'
            : '[MAP] Partition table offsets verified against flash capacity.',
          ...orderedSegments.map(
            (seg) =>
              `[WRITE] Flashing ${seg.filename} (${formatBytes(seg.sizeBytes)}) -> ${formatHexOffset(seg.offset)}`,
          ),
          verifyAfterWrite
            ? '[VERIFY] Read-back SHA-256 verification passed for all written segments.'
            : '[WARN] Verification skipped by user setting.',
          `[RESET] Done. ${device.resetSequence}`,
        ];

    setLogs([steps[0]]);
    let stepIdx = 1;

    timerRef.current = window.setInterval(() => {
      if (stepIdx >= steps.length) {
        clearTimer();
        setProgress(100);
        setStatus('done');
        return;
      }

      setLogs((prev) => [...prev, steps[stepIdx]]);
      setProgress(Math.min(96, Math.round(((stepIdx + 1) / steps.length) * 100)));
      stepIdx += 1;
    }, 360);
  }

  function cancelSimulation() {
    clearTimer();
    setStatus('idle');
    setProgress(0);
    setLogs((prev) => [...prev, '[CANCELLED] Simulation cancelled by user.']);
  }

  function resetSimulation() {
    clearTimer();
    setStatus('idle');
    setProgress(0);
    setLogs([]);
  }

  const warningBodyFallback = isFallbackKey(language, 'warningBody');
  const flashSubtitleFallback = isFallbackKey(language, 'flashSubtitle');

  const selectClass =
    'w-full min-h-[42px] appearance-none rounded-lg border border-paper-border-strong bg-paper-subtle py-2 ps-3 pe-9 text-sm text-paper-ink disabled:opacity-60 dark:border-obsidian-border-strong dark:bg-obsidian-input dark:text-obsidian-ink';

  return (
    <div className="space-y-6">
      {/* Safety Warning Banner */}
      <div
        role="alert"
        className="flex flex-col gap-4 rounded-xl border border-paper-accent-border bg-paper-accent-soft p-5 dark:border-obsidian-accent-border dark:bg-obsidian-accent-soft sm:flex-row sm:items-start sm:justify-between"
      >
        <div className="flex gap-3">
          <AlertTriangle
            className="mt-0.5 h-5 w-5 shrink-0 text-paper-accent dark:text-obsidian-accent-text"
            aria-hidden="true"
          />
          <div className="space-y-1">
            <h2 className="text-sm font-semibold text-paper-accent-ink dark:text-obsidian-accent-text">
              {t.warningTitle}
            </h2>
            <p
              dir={warningBodyFallback ? 'ltr' : undefined}
              lang={warningBodyFallback ? 'en' : undefined}
              className={`text-sm leading-relaxed text-paper-accent-body dark:text-obsidian-accent-body ${
                warningBodyFallback ? 'text-start' : ''
              }`}
            >
              {t.warningBody}
            </p>
          </div>
        </div>
        <button
          type="button"
          onClick={onOpenBackup}
          className="inline-flex shrink-0 items-center justify-center gap-2 rounded-lg border border-paper-accent-border bg-paper-surface px-3.5 py-2 min-h-[40px] text-xs font-medium text-paper-accent-ink hover:bg-paper-accent-soft transition-colors duration-150 whitespace-nowrap dark:border-obsidian-accent-border dark:bg-obsidian-surface dark:text-obsidian-accent-text dark:hover:bg-obsidian-selected"
        >
          <Archive className="h-3.5 w-3.5" aria-hidden="true" />
          {t.actionBackupFirst}
        </button>
      </div>

      {/* Main Split Grid */}
      <div className="grid gap-6 lg:grid-cols-12 items-start">
        {/* Left: Configuration Form */}
        <section className="lg:col-span-7 rounded-xl border border-paper-border bg-paper-surface p-6 dark:border-obsidian-border dark:bg-obsidian-surface space-y-5">
          <div>
            <h1 className="text-2xl font-semibold tracking-tight text-paper-ink dark:text-obsidian-ink">
              {t.flashTitle}
            </h1>
            <p
              dir={flashSubtitleFallback ? 'ltr' : undefined}
              lang={flashSubtitleFallback ? 'en' : undefined}
              className={`mt-1 text-sm text-paper-ink-secondary dark:text-obsidian-ink-secondary ${
                flashSubtitleFallback ? 'text-start' : ''
              }`}
            >
              {t.flashSubtitle}
            </p>
          </div>

          <div className="grid gap-4 sm:grid-cols-2">
            {/* Device Select */}
            <div className="space-y-1.5">
              <div className="flex min-h-[28px] items-center gap-1">
                <label
                  htmlFor="flash-device"
                  className="text-xs font-medium text-paper-ink dark:text-obsidian-ink"
                >
                  {t.labelDevice}
                </label>
                <InfoTooltip text={t.tipDevice} enabled={tooltipsEnabled} ariaLabel={t.tooltipInfoLabel} />
              </div>
              <div className="relative">
                <select
                  id="flash-device"
                  disabled={isRunning}
                  value={device.id}
                  onChange={(e) => {
                    onSelectDevice(e.target.value);
                    setAcceptedRisk(false);
                    resetSimulation();
                  }}
                  className={selectClass}
                >
                  {DEVICES.map((d) => (
                    <option key={d.id} value={d.id}>
                      {d.name} ({chipLabel(d.chip)} · {d.flashSizeMb} MB)
                    </option>
                  ))}
                </select>
                <ChevronDown
                  className="pointer-events-none absolute end-3 top-1/2 h-4 w-4 -translate-y-1/2 text-paper-ink-muted dark:text-obsidian-ink-muted"
                  aria-hidden="true"
                />
              </div>
            </div>

            {/* Serial Port */}
            <div className="space-y-1.5">
              <div className="flex min-h-[28px] items-center gap-1">
                <label
                  htmlFor="flash-port"
                  className="text-xs font-medium text-paper-ink dark:text-obsidian-ink"
                >
                  {t.labelSerialPort}
                </label>
                <InfoTooltip
                  text="USB serial device exposed by a data-capable USB-C cable (/dev/ttyACM0 on Linux, cu.usbmodem* on macOS, COMx on Windows)."
                  enabled={tooltipsEnabled}
                  ariaLabel={t.tooltipInfoLabel}
                />
              </div>
              <div className="relative" dir="ltr">
                <select
                  id="flash-port"
                  disabled={isRunning}
                  value={serialPort}
                  onChange={(e) => {
                    onChangeSerialPort(e.target.value);
                    resetSimulation();
                  }}
                  className={`${selectClass} font-mono`}
                >
                  <option value="/dev/ttyACM0">/dev/ttyACM0 (Linux USB-C)</option>
                  <option value="/dev/ttyUSB0">/dev/ttyUSB0 (Linux CP210x)</option>
                  <option value="/dev/cu.usbmodem14201">/dev/cu.usbmodem14201 (macOS)</option>
                  <option value="COM3">COM3 (Windows USB Serial)</option>
                </select>
                <ChevronDown
                  className="pointer-events-none absolute end-3 top-1/2 h-4 w-4 -translate-y-1/2 text-paper-ink-muted dark:text-obsidian-ink-muted"
                  aria-hidden="true"
                />
              </div>
            </div>
          </div>

          {/* Firmware Preset + Baud Rate */}
          <div className="grid gap-4 sm:grid-cols-2">
            <div className="space-y-1.5">
              <div className="flex min-h-[28px] items-center gap-1">
                <label
                  htmlFor="flash-firmware"
                  className="text-xs font-medium text-paper-ink dark:text-obsidian-ink"
                >
                  {t.labelFirmware}
                </label>
                <InfoTooltip text={t.tipFirmware} enabled={tooltipsEnabled} ariaLabel={t.tooltipInfoLabel} />
              </div>
              <div className="relative" dir="ltr">
                <select
                  id="flash-firmware"
                  disabled={isRunning}
                  value={selectedFirmwareId}
                  onChange={(e) => {
                    fileReadIdRef.current += 1;
                    onSelectFirmware(e.target.value);
                    setCustomFile(null);
                    setAcceptedRisk(false);
                    resetSimulation();
                  }}
                  className={selectClass}
                >
                  {FIRMWARES.map((fw) => (
                    <option key={fw.id} value={fw.id}>
                      {fw.name} ({fw.layoutMode})
                    </option>
                  ))}
                </select>
                <ChevronDown
                  className="pointer-events-none absolute end-3 top-1/2 h-4 w-4 -translate-y-1/2 text-paper-ink-muted dark:text-obsidian-ink-muted"
                  aria-hidden="true"
                />
              </div>
            </div>

            <div className="space-y-1.5">
              <div className="flex min-h-[28px] items-center gap-1">
                <label
                  htmlFor="flash-baud"
                  className="text-xs font-medium text-paper-ink dark:text-obsidian-ink"
                >
                  {t.labelBaudRate}
                </label>
                <InfoTooltip text={t.tipBaudRate} enabled={tooltipsEnabled} ariaLabel={t.tooltipInfoLabel} />
              </div>
              <div className="relative" dir="ltr">
                <select
                  id="flash-baud"
                  disabled={isRunning}
                  value={baudRate}
                  onChange={(e) => {
                    setBaudRate(Number(e.target.value) as BaudRate);
                    resetSimulation();
                  }}
                  className={`${selectClass} font-mono tabular-nums`}
                >
                  <option value={921600}>921600 baud (Fast USB-C)</option>
                  <option value={460800}>460800 baud (Balanced)</option>
                  <option value={115200}>115200 baud (Safe Recovery)</option>
                </select>
                <ChevronDown
                  className="pointer-events-none absolute end-3 top-1/2 h-4 w-4 -translate-y-1/2 text-paper-ink-muted dark:text-obsidian-ink-muted"
                  aria-hidden="true"
                />
              </div>
            </div>
          </div>

          {/* Local .bin Attachment */}
          <div className="flex flex-col sm:flex-row sm:items-center sm:justify-between gap-3 rounded-lg border border-dashed border-paper-border-strong bg-paper-subtle px-4 py-3 dark:border-obsidian-border-strong dark:bg-obsidian-subtle">
            <div className="min-w-0">
              <p className={`text-xs font-medium text-paper-ink dark:text-obsidian-ink truncate text-start ${customFile ? 'bidi-ltr font-mono' : ''}`}>
                {customFile ? customFile.name : t.labelAttachLocalBin}
              </p>
              <p className={`text-xs text-paper-ink-muted dark:text-obsidian-ink-muted tabular-nums text-start ${customFile ? 'bidi-ltr' : ''}`}>
                {customFile
                  ? `${formatBytes(customFile.size)} · 0x000000`
                  : t.labelAttachLocalDesc}
              </p>
            </div>
            <div className="flex items-center gap-2 shrink-0">
              <label
                className={`inline-flex min-h-[38px] items-center gap-1.5 rounded-lg border border-paper-border-strong bg-paper-surface px-3 py-1.5 text-xs font-medium text-paper-ink hover:bg-paper-hover transition-colors duration-150 dark:border-obsidian-border-strong dark:bg-obsidian-selected dark:text-obsidian-ink dark:hover:bg-obsidian-hover ${
                  isRunning ? 'opacity-50 pointer-events-none' : 'cursor-pointer'
                }`}
              >
                <Upload className="h-3.5 w-3.5" aria-hidden="true" />
                {t.actionChooseBin}
                <input
                  type="file"
                  accept=".bin"
                  disabled={isRunning}
                  className="sr-only"
                  onChange={(e) => {
                    const file = e.target.files?.[0];
                    e.target.value = '';
                    if (!file) return;
                    const readId = ++fileReadIdRef.current;
                    const name = file.name;
                    const size = file.size;
                    setAcceptedRisk(false);
                    resetSimulation();
                    if (size <= 0) {
                      setCustomFile({
                        name,
                        size: 0,
                        detectedChip: null,
                        chipId: null,
                        headerError: 'Empty 0-byte file',
                      });
                      return;
                    }
                    void file.slice(0, 24).arrayBuffer().then((buf) => {
                      if (readId !== fileReadIdRef.current) return;
                      const parsed = parseEspImageHeader(new Uint8Array(buf));
                      if (parsed.ok) {
                        setCustomFile({
                          name,
                          size,
                          detectedChip: parsed.header.detectedChip,
                          chipId: parsed.header.chipId,
                          headerError: null,
                        });
                      } else {
                        setCustomFile({
                          name,
                          size,
                          detectedChip: null,
                          chipId: null,
                          headerError: parsed.reason,
                        });
                      }
                    }).catch(() => {
                      if (readId !== fileReadIdRef.current) return;
                      setCustomFile({
                        name,
                        size,
                        detectedChip: null,
                        chipId: null,
                        headerError: 'Could not read binary header from file.',
                      });
                    });
                  }}
                />
              </label>
              {customFile && (
                <button
                  type="button"
                  disabled={isRunning}
                  onClick={() => {
                    fileReadIdRef.current += 1;
                    setCustomFile(null);
                    setAcceptedRisk(false);
                    resetSimulation();
                  }}
                  className="min-h-[38px] px-2 text-xs text-paper-ink-muted underline hover:text-paper-ink disabled:opacity-50 dark:text-obsidian-ink-muted dark:hover:text-obsidian-ink transition-colors duration-150"
                >
                  {t.actionClear}
                </button>
              )}
            </div>
          </div>

          {/* Safety Flags (InfoTooltip unnested from <label> for clean accessible names) */}
          <div className="flex flex-wrap items-center gap-x-5 gap-y-2 pt-1">
            <div className="flex min-h-[36px] items-center gap-0.5">
              <label className="inline-flex items-center gap-2 text-xs text-paper-ink dark:text-obsidian-ink cursor-pointer">
                <input
                  type="checkbox"
                  disabled={isRunning || verifyOnly}
                  checked={verifyAfterWrite}
                  onChange={(e) => {
                    setVerifyAfterWrite(e.target.checked);
                    resetSimulation();
                  }}
                  className="h-4 w-4 rounded accent-paper-accent dark:accent-obsidian-accent"
                />
                <span>{t.labelVerifySha256}</span>
              </label>
              <InfoTooltip text={t.tipVerify} enabled={tooltipsEnabled} ariaLabel={t.tooltipInfoLabel} />
            </div>

            <div className="flex min-h-[36px] items-center gap-0.5">
              <label className="inline-flex items-center gap-2 text-xs text-paper-ink dark:text-obsidian-ink cursor-pointer">
                <input
                  type="checkbox"
                  disabled={isRunning}
                  checked={repairPartitions}
                  onChange={(e) => {
                    const next = e.target.checked;
                    setRepairPartitions(next);
                    if (next) setVerifyOnly(false);
                    resetSimulation();
                  }}
                  className="h-4 w-4 rounded accent-paper-accent dark:accent-obsidian-accent"
                />
                <span>{t.labelRepairLayout}</span>
              </label>
              <InfoTooltip text={t.tipRepair} enabled={tooltipsEnabled} ariaLabel={t.tooltipInfoLabel} />
            </div>

            <div className="flex min-h-[36px] items-center gap-0.5">
              <label className="inline-flex items-center gap-2 text-xs text-paper-ink dark:text-obsidian-ink cursor-pointer">
                <input
                  type="checkbox"
                  disabled={isRunning}
                  checked={eraseBeforeWrite}
                  onChange={(e) => {
                    const next = e.target.checked;
                    setEraseBeforeWrite(next);
                    if (next) setVerifyOnly(false);
                    resetSimulation();
                  }}
                  className="h-4 w-4 rounded accent-paper-accent dark:accent-obsidian-accent"
                />
                <span>{t.labelEraseAllFlash}</span>
              </label>
              <InfoTooltip text={t.tipErase} enabled={tooltipsEnabled} ariaLabel={t.tooltipInfoLabel} />
            </div>

            <div className="flex min-h-[36px] items-center gap-0.5">
              <label className="inline-flex items-center gap-2 text-xs text-paper-ink dark:text-obsidian-ink cursor-pointer">
                <input
                  type="checkbox"
                  disabled={isRunning}
                  checked={verifyOnly}
                  onChange={(e) => {
                    const next = e.target.checked;
                    setVerifyOnly(next);
                    if (next) {
                      setEraseBeforeWrite(false);
                      setRepairPartitions(false);
                    }
                    resetSimulation();
                  }}
                  className="h-4 w-4 rounded accent-paper-accent dark:accent-obsidian-accent"
                />
                <span>{t.labelVerifyOnly}</span>
              </label>
            </div>
          </div>

          {/* Compatibility Notice */}
          {!compatible && (
            <div
              role="alert"
              className="rounded-lg border border-status-err-border bg-status-err-bg px-4 py-3 text-xs text-status-err-ink dark:border-status-err-dark-border dark:bg-status-err-dark-bg dark:text-status-err-dark-ink"
            >
              {customFileProblem ? (
                <span>{customFileProblem} Nuflash blocks this write to prevent bricking.</span>
              ) : (
                <>
                  Chip mismatch: <strong>{firmware.name}</strong> supports{' '}
                  <span className="bidi-ltr">{firmware.supportedChips.map(chipLabel).join(', ')}</span>, while{' '}
                  <strong>{device.name}</strong> uses <span className="bidi-ltr">{chipLabel(device.chip)}</span>. Nuflash blocks this write to prevent bricking.
                </>
              )}
            </div>
          )}

          {/* Responsibility Checkbox */}
          <label className="flex items-start gap-2.5 rounded-lg border border-paper-border bg-paper-subtle p-3.5 text-xs font-medium leading-relaxed text-paper-ink dark:border-obsidian-border dark:bg-obsidian-subtle dark:text-obsidian-ink cursor-pointer">
            <input
              type="checkbox"
              disabled={isRunning}
              checked={acceptedRisk}
              onChange={(e) => setAcceptedRisk(e.target.checked)}
              className="mt-0.5 h-4 w-4 shrink-0 rounded accent-paper-accent dark:accent-obsidian-accent"
            />
            <span>{t.riskAcknowledge}</span>
          </label>

          {/* Actions */}
          <div className="flex flex-wrap items-center gap-3 pt-1">
            <button
              type="button"
              disabled={!acceptedRisk || !compatible || isRunning}
              onClick={startFlashSimulation}
              className="nf-btn-primary inline-flex min-h-[44px] items-center justify-center gap-2 rounded-lg bg-paper-accent px-5 py-2.5 text-sm font-semibold text-white hover:bg-paper-accent-hover transition-colors duration-150 whitespace-nowrap dark:bg-obsidian-accent dark:text-obsidian-accent-ink dark:hover:bg-obsidian-accent-hover"
            >
              {isRunning ? (
                <Loader2 className="h-4 w-4 animate-spin" aria-hidden="true" />
              ) : (
                <HardDriveUpload className="h-4 w-4" aria-hidden="true" />
              )}
              {isRunning ? `${progress}%` : t.actionFlash}
            </button>
            {isRunning && (
              <button
                type="button"
                onClick={cancelSimulation}
                className="inline-flex min-h-[44px] items-center gap-1.5 rounded-lg border border-status-err-border bg-status-err-bg px-4 py-2.5 text-sm font-medium text-status-err-ink hover:opacity-90 transition-colors duration-150 whitespace-nowrap dark:border-status-err-dark-border dark:bg-status-err-dark-bg dark:text-status-err-dark-ink"
              >
                <Square className="h-3.5 w-3.5" aria-hidden="true" />
                {t.actionCancel}
              </button>
            )}
            {status !== 'idle' && !isRunning && (
              <button
                type="button"
                onClick={resetSimulation}
                className="inline-flex min-h-[44px] items-center gap-1.5 rounded-lg border border-paper-border-strong bg-transparent px-4 py-2.5 text-sm font-medium text-paper-ink hover:bg-paper-hover transition-colors duration-150 whitespace-nowrap dark:border-obsidian-border-strong dark:text-obsidian-ink dark:hover:bg-obsidian-hover"
              >
                <RotateCcw className="h-4 w-4" aria-hidden="true" />
                {t.actionReset}
              </button>
            )}
            <span className="text-xs text-paper-ink-muted dark:text-obsidian-ink-muted">
              {t.previewModeNote}
            </span>
          </div>
        </section>

        {/* Right: Device Details, Segment Map, Progress & Logs */}
        <aside className="lg:col-span-5 flex flex-col gap-6">
          <div className="rounded-xl border border-paper-border bg-paper-surface p-5 dark:border-obsidian-border dark:bg-obsidian-surface space-y-4">
            <div className="flex items-start justify-between gap-3">
              <div>
                <p className="text-xs text-paper-ink-muted dark:text-obsidian-ink-muted">
                  {device.manufacturer} · <span className="bidi-ltr">{chipLabel(device.chip)}</span> · <span className="bidi-ltr">{device.flashSizeMb} MB</span>
                </p>
                <h2 className="text-base font-semibold text-paper-ink dark:text-obsidian-ink">
                  {device.name}
                </h2>
              </div>
              <Cpu className="h-5 w-5 shrink-0 text-paper-ink-muted dark:text-obsidian-ink-muted" aria-hidden="true" />
            </div>

            <div className="space-y-2 border-t border-paper-border-soft pt-3 text-start text-xs text-paper-ink-secondary dark:border-obsidian-border-soft dark:text-obsidian-ink-secondary">
              <p>
                <span className="font-medium text-paper-ink dark:text-obsidian-ink">{t.labelBootMode}</span>{' '}
                <span className="bidi-ltr">{device.bootSequence}</span>
              </p>
              <p>
                <span className="font-medium text-paper-ink dark:text-obsidian-ink">{t.labelSourceSpec}</span>{' '}
                <span className="bidi-ltr">{customFile ? 'Local binary (0x000000 merged)' : firmware.flashingSource}</span>
              </p>
            </div>

            {/* Segment Offset Table */}
            <div className="overflow-x-auto border-t border-paper-border-soft pt-3 dark:border-obsidian-border-soft">
              <table className="w-full text-start text-xs">
                <thead>
                  <tr className="text-paper-ink-muted dark:text-obsidian-ink-muted">
                    <th className="pb-2 px-2.5 first:ps-0 last:pe-0 text-start font-medium">{t.colSegment}</th>
                    <th className="pb-2 px-2.5 first:ps-0 last:pe-0 text-start font-medium">{t.colOffset}</th>
                    <th className="pb-2 px-2.5 first:ps-0 last:pe-0 text-end font-medium">{t.colSize}</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-paper-border-soft dark:divide-obsidian-border-soft font-mono tabular-nums">
                  {segments.map((seg) => (
                    <tr key={`${seg.label}-${seg.offset}`}>
                      <td className="py-2 px-2.5 first:ps-0 last:pe-0 text-start font-sans text-paper-ink dark:text-obsidian-ink">
                        <span className="bidi-ltr">{seg.label}</span>
                      </td>
                      <td className="py-2 px-2.5 first:ps-0 last:pe-0 text-start text-paper-accent dark:text-obsidian-accent-hover">
                        <span className="bidi-ltr">{formatHexOffset(seg.offset)}</span>
                      </td>
                      <td className="py-2 px-2.5 first:ps-0 last:pe-0 text-end text-paper-ink-secondary dark:text-obsidian-ink-secondary">
                        <span className="bidi-ltr">{formatBytes(seg.sizeBytes)}</span>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </div>

          {/* Serial Output / Progress Console */}
          <div className="rounded-xl border border-paper-border bg-console-bg p-5 text-obsidian-ink dark:border-obsidian-border dark:bg-console-well flex flex-col gap-3">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-2 text-xs font-medium text-console-text">
                <Terminal className="h-4 w-4" aria-hidden="true" />
                <span>{t.flashOutputTitle}</span>
              </div>
              {status === 'done' ? (
                <span className="inline-flex items-center gap-1 text-xs font-medium text-status-ok-dark-ink">
                  <CheckCircle2 className="h-3.5 w-3.5" aria-hidden="true" />
                  {t.statusComplete}
                </span>
              ) : (
                <span className="bidi-ltr font-mono text-xs tabular-nums text-console-log">
                  {progress}%
                </span>
              )}
            </div>

            <progress
              value={progress}
              max={100}
              aria-label={t.ariaFlashProgress}
              className="nf-progress h-1.5 w-full overflow-hidden rounded-full bg-console-track accent-obsidian-accent [&::-webkit-progress-bar]:bg-console-track [&::-webkit-progress-value]:bg-obsidian-accent [&::-moz-progress-bar]:bg-obsidian-accent"
            />

            <div
              dir="ltr"
              role="log"
              aria-live="polite"
              aria-relevant="additions text"
              className="bidi-ltr text-start rounded-lg bg-console-well p-3 font-mono text-xs leading-relaxed text-console-log overflow-x-auto border border-console-border"
            >
              <p className="text-obsidian-accent mb-1">$ {commandPreview}</p>
              {logs.length === 0 ? (
                <p dir="auto" className="text-console-log">
                  {t.labelReadyConsole}
                </p>
              ) : (
                logs.map((line, i) => (
                  <p key={i} className="whitespace-pre-wrap">
                    {line}
                  </p>
                ))
              )}
            </div>

            <div className="flex items-center justify-between text-xs pt-1">
              {hasHardSafetyBlock ? (
                <span className="inline-flex items-center gap-1.5 text-status-err-dark-ink">
                  <AlertTriangle className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                  {t.statusBlockedSafety}
                </span>
              ) : isAwaitingRisk ? (
                <span className="inline-flex items-center gap-1.5 text-obsidian-accent-text">
                  <Info className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                  {t.statusAwaitingRisk}
                </span>
              ) : (
                <span className="inline-flex items-center gap-1.5 text-status-ok-dark-ink">
                  <ShieldCheck className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                  {t.statusReadyPlan}
                </span>
              )}
            </div>
          </div>
        </aside>
      </div>
    </div>
  );
}
