import { Archive, CheckCircle2, ChevronDown, Download, Loader2, Square, Trash2 } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { APP_VERSION, DEVICES } from '../data/catalog';
import {
  buildBackupRecord,
  chipLabel,
  computeBackupCommand,
  formatBytes,
  formatHexOffset,
  getBackupRange,
} from '../data/flasherEngine';
import { isFallbackKey, type UiStrings } from '../i18n/languages';
import type { BackupRecord, BaudRate } from '../types/nuflash';
import { InfoTooltip } from './InfoTooltip';

interface BackupViewProps {
  t: UiStrings;
  language: string;
  tooltipsEnabled: boolean;
  defaultBaudRate: BaudRate;
  serialPort: string;
  onChangeSerialPort: (port: string) => void;
  selectedDeviceId: string;
  onSelectDevice: (id: string) => void;
  backups: BackupRecord[];
  onAddBackup: (record: BackupRecord) => void;
  onDeleteBackup: (id: string) => void;
  onClearBackups: () => void;
}

export function BackupView({
  t,
  language,
  tooltipsEnabled,
  defaultBaudRate,
  serialPort,
  onChangeSerialPort,
  selectedDeviceId,
  onSelectDevice,
  backups,
  onAddBackup,
  onDeleteBackup,
  onClearBackups,
}: BackupViewProps) {
  const [scope, setScope] = useState<'full' | 'partitions' | 'app0'>('full');
  const [running, setRunning] = useState(false);
  const [progress, setProgress] = useState(0);
  const [lastCreated, setLastCreated] = useState<BackupRecord | null>(null);
  const [cancelledMsg, setCancelledMsg] = useState(false);
  const timerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (timerRef.current !== null) {
        window.clearInterval(timerRef.current);
      }
    };
  }, []);

  const device = useMemo(
    () => DEVICES.find((d) => d.id === selectedDeviceId) ?? DEVICES[0],
    [selectedDeviceId],
  );

  const app0Range = useMemo(() => getBackupRange(device.flashSizeMb, 'app0'), [device.flashSizeMb]);
  const range = useMemo(() => getBackupRange(device.flashSizeMb, scope), [device.flashSizeMb, scope]);
  const backupCmd = useMemo(
    () =>
      computeBackupCommand(
        serialPort,
        device,
        scope,
        defaultBaudRate,
        `${device.id}-${scope}-backup.bin`,
      ),
    [serialPort, device, scope, defaultBaudRate],
  );

  function clearTimer() {
    if (timerRef.current !== null) {
      window.clearInterval(timerRef.current);
      timerRef.current = null;
    }
  }

  function startBackup() {
    if (running) return;
    clearTimer();
    setRunning(true);
    setProgress(8);
    setLastCreated(null);
    setCancelledMsg(false);

    let current = 8;
    timerRef.current = window.setInterval(() => {
      current += 23;
      if (current >= 100) {
        clearTimer();
        setProgress(100);
        setRunning(false);
        const record = buildBackupRecord(device, scope, new Date().toISOString());
        setLastCreated(record);
        onAddBackup(record);
      } else {
        setProgress(current);
      }
    }, 240);
  }

  function cancelBackup() {
    clearTimer();
    setRunning(false);
    setProgress(0);
    setCancelledMsg(true);
  }

  function downloadManifest(record: BackupRecord) {
    const payload = JSON.stringify(
      {
        nuflash_version: APP_VERSION,
        mode: 'web-preview-manifest',
        ...record,
      },
      null,
      2,
    );
    const blob = new Blob([payload], { type: 'application/json' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = record.filename.replace(/\.bin$/, '.manifest.json');
    a.click();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
  }

  const backupSubtitleFallback = isFallbackKey(language, 'backupSubtitle');
  const bytesRead = Math.round((range.lengthBytes * progress) / 100);
  const selectClass =
    'w-full min-h-[42px] appearance-none rounded-lg border border-paper-border-strong bg-paper-subtle py-2 ps-3 pe-9 text-sm text-paper-ink disabled:opacity-60 dark:border-obsidian-border-strong dark:bg-obsidian-input dark:text-obsidian-ink';

  return (
    <div className="space-y-6">
      <section className="rounded-xl border border-paper-border bg-paper-surface p-6 dark:border-obsidian-border dark:bg-obsidian-surface space-y-5">
        <div>
          <h1 className="text-2xl font-semibold tracking-tight text-paper-ink dark:text-obsidian-ink">
            {t.backupTitle}
          </h1>
          <p
            dir={backupSubtitleFallback ? 'ltr' : undefined}
            lang={backupSubtitleFallback ? 'en' : undefined}
            className={`mt-1 text-sm text-paper-ink-secondary dark:text-obsidian-ink-secondary ${
              backupSubtitleFallback ? 'text-start' : ''
            }`}
          >
            {t.backupSubtitle}
          </p>
        </div>

        <div className="grid gap-4 sm:grid-cols-3">
          <div className="space-y-1.5">
            <div className="flex min-h-[28px] items-center">
              <label htmlFor="backup-device" className="text-xs font-medium text-paper-ink dark:text-obsidian-ink">
                {t.labelDevice}
              </label>
            </div>
            <div className="relative">
              <select
                id="backup-device"
                disabled={running}
                value={device.id}
                onChange={(e) => onSelectDevice(e.target.value)}
                className={selectClass}
              >
                {DEVICES.map((d) => (
                  <option key={d.id} value={d.id}>
                    {d.name} ({d.flashSizeMb} MB)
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
              <label htmlFor="backup-scope" className="text-xs font-medium text-paper-ink dark:text-obsidian-ink">
                {t.backupScopeLabel}
              </label>
              <InfoTooltip text={t.tipBackupScope} enabled={tooltipsEnabled} ariaLabel={t.tooltipInfoLabel} />
            </div>
            <div className="relative">
              <select
                id="backup-scope"
                disabled={running}
                value={scope}
                onChange={(e) => setScope(e.target.value as 'full' | 'partitions' | 'app0')}
                className={selectClass}
              >
                <option value="full">{t.labelScopeFull} ({device.flashSizeMb} MB · {t.labelRecommended})</option>
                <option value="partitions">{t.labelScopePartitions}</option>
                <option value="app0">
                  {t.labelScopeApp0} ({formatBytes(app0Range.lengthBytes)})
                </option>
              </select>
              <ChevronDown
                className="pointer-events-none absolute end-3 top-1/2 h-4 w-4 -translate-y-1/2 text-paper-ink-muted dark:text-obsidian-ink-muted"
                aria-hidden="true"
              />
            </div>
          </div>

          <div className="space-y-1.5">
            <div className="flex min-h-[28px] items-center">
              <label htmlFor="backup-port" className="text-xs font-medium text-paper-ink dark:text-obsidian-ink">
                {t.labelSerialPort}
              </label>
            </div>
            <div className="relative" dir="ltr">
              <select
                id="backup-port"
                disabled={running}
                value={serialPort}
                onChange={(e) => onChangeSerialPort(e.target.value)}
                className={`${selectClass} font-mono`}
              >
                <option value="/dev/ttyACM0">/dev/ttyACM0</option>
                <option value="/dev/ttyUSB0">/dev/ttyUSB0</option>
                <option value="/dev/cu.usbmodem14201">/dev/cu.usbmodem14201</option>
                <option value="COM3">COM3</option>
              </select>
              <ChevronDown
                className="pointer-events-none absolute end-3 top-1/2 h-4 w-4 -translate-y-1/2 text-paper-ink-muted dark:text-obsidian-ink-muted"
                aria-hidden="true"
              />
            </div>
          </div>
        </div>

        <div
          dir="ltr"
          className="bidi-ltr text-start rounded-lg border border-paper-border-soft bg-paper-subtle px-4 py-3 font-mono text-xs text-paper-ink-secondary overflow-x-auto dark:border-obsidian-border-soft dark:bg-console-well dark:text-console-text"
        >
          $ {backupCmd}
        </div>

        <div className="flex flex-wrap items-center justify-between gap-4">
          <div className="text-xs text-paper-ink-secondary dark:text-obsidian-ink-secondary tabular-nums space-y-1">
            <p>
              {t.labelRange} <span className="bidi-ltr font-mono text-paper-ink dark:text-obsidian-ink">{formatHexOffset(range.startOffset)}</span> –{' '}
              <span className="bidi-ltr font-mono text-paper-ink dark:text-obsidian-ink">
                {formatHexOffset(range.startOffset + range.lengthBytes)}
              </span>{' '}
              · <span className="bidi-ltr">{formatBytes(range.lengthBytes)}</span> · <span className="bidi-ltr">{chipLabel(device.chip)}</span>
            </p>
            {range.capped && (
              <p className="text-paper-accent dark:text-obsidian-accent-text">
                {t.backupCappedWarning}
              </p>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-2.5">
            <button
              type="button"
              disabled={running}
              onClick={startBackup}
              className="nf-btn-primary inline-flex min-h-[44px] items-center gap-2 rounded-lg bg-paper-accent px-5 py-2.5 text-sm font-semibold text-white hover:bg-paper-accent-hover transition-colors duration-150 whitespace-nowrap dark:bg-obsidian-accent dark:text-obsidian-accent-ink dark:hover:bg-obsidian-accent-hover"
            >
              {running ? (
                <Loader2 className="h-4 w-4 animate-spin" aria-hidden="true" />
              ) : (
                <Archive className="h-4 w-4" aria-hidden="true" />
              )}
              {running ? `${progress}%` : t.actionBackup}
            </button>
            {running && (
              <button
                type="button"
                onClick={cancelBackup}
                className="inline-flex min-h-[44px] items-center gap-1.5 rounded-lg border border-status-err-border bg-status-err-bg px-4 py-2.5 text-sm font-medium text-status-err-ink hover:opacity-90 transition-colors duration-150 whitespace-nowrap dark:border-status-err-dark-border dark:bg-status-err-dark-bg dark:text-status-err-dark-ink"
              >
                <Square className="h-3.5 w-3.5" aria-hidden="true" />
                {t.actionCancel}
              </button>
            )}
          </div>
        </div>

        <div aria-live="polite" className="space-y-3">
          {running && (
            <div className="space-y-1.5">
              <div className="flex items-center justify-between text-xs text-paper-ink-secondary dark:text-obsidian-ink-secondary tabular-nums">
                <span>{t.labelReadingSnapshot}</span>
                <span className="bidi-ltr font-mono">
                  {formatBytes(bytesRead)} / {formatBytes(range.lengthBytes)} ({progress}%)
                </span>
              </div>
              <progress
                value={progress}
                max={100}
                aria-label={t.ariaBackupProgress}
                className="nf-progress h-1.5 w-full overflow-hidden rounded-full bg-paper-selected accent-paper-accent [&::-webkit-progress-bar]:bg-paper-selected [&::-webkit-progress-value]:bg-paper-accent [&::-moz-progress-bar]:bg-paper-accent dark:bg-console-track dark:accent-obsidian-accent dark:[&::-webkit-progress-bar]:bg-console-track dark:[&::-webkit-progress-value]:bg-obsidian-accent dark:[&::-moz-progress-bar]:bg-obsidian-accent"
              />
            </div>
          )}

          {cancelledMsg && !running && (
            <div className="rounded-lg border border-paper-border-strong bg-paper-subtle px-4 py-3 text-xs text-paper-ink-secondary dark:border-obsidian-border-strong dark:bg-obsidian-subtle dark:text-obsidian-ink-secondary">
              {t.labelBackupCancelled}
            </div>
          )}

          {lastCreated && (
            <div className="nf-view-enter flex flex-wrap items-center justify-between gap-3 rounded-lg border border-status-ok-border bg-status-ok-bg px-4 py-3 text-xs text-status-ok-ink dark:border-status-ok-ink dark:bg-status-ok-dark-bg dark:text-status-ok-dark-ink">
              <div className="flex items-center gap-2">
                <CheckCircle2 className="h-4 w-4 shrink-0" aria-hidden="true" />
                <span>
                  {t.labelBackupRecorded} <strong className="bidi-ltr font-mono">{lastCreated.filename}</strong>
                </span>
              </div>
              <button
                type="button"
                onClick={() => downloadManifest(lastCreated)}
                className="inline-flex min-h-[36px] items-center gap-1.5 font-medium underline"
              >
                <Download className="h-3.5 w-3.5" aria-hidden="true" />
                {t.actionDownloadManifest}
              </button>
            </div>
          )}
        </div>
      </section>

      {/* Backup History Table */}
      <section className="rounded-xl border border-paper-border bg-paper-surface p-6 dark:border-obsidian-border dark:bg-obsidian-surface space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 className="text-base font-semibold text-paper-ink dark:text-obsidian-ink">
              {t.backupHistoryTitle}
            </h2>
            <p className="text-xs text-paper-ink-muted dark:text-obsidian-ink-muted">
              {t.backupDigestNote}
            </p>
          </div>
          <div className="flex items-center gap-3">
            <span className="text-xs text-paper-ink-muted dark:text-obsidian-ink-muted tabular-nums">
              {backups.length} {backups.length === 1 ? 'snapshot' : 'snapshots'}
            </span>
            {backups.length > 0 && (
              <button
                type="button"
                onClick={onClearBackups}
                className="min-h-[36px] px-1 text-xs font-medium text-paper-ink-muted hover:text-status-err-ink underline dark:text-obsidian-ink-muted dark:hover:text-status-err-dark-ink transition-colors duration-150"
              >
                {t.actionClearHistory}
              </button>
            )}
          </div>
        </div>

        {backups.length === 0 ? (
          <p className="py-6 text-sm text-paper-ink-muted dark:text-obsidian-ink-muted">
            {t.labelNoBackups}
          </p>
        ) : (
          <div className="overflow-x-auto">
            <table className="w-full text-start text-xs">
              <thead>
                <tr className="border-b border-paper-border-soft text-paper-ink-muted dark:border-obsidian-border-soft dark:text-obsidian-ink-muted">
                  <th className="pb-2.5 px-2.5 first:ps-0 last:pe-0 text-start font-medium">{t.colReader}</th>
                  <th className="pb-2.5 px-2.5 first:ps-0 last:pe-0 text-start font-medium">{t.colScope}</th>
                  <th className="pb-2.5 px-2.5 first:ps-0 last:pe-0 text-end font-medium">{t.colSize}</th>
                  <th className="pb-2.5 px-2.5 first:ps-0 last:pe-0 text-start font-medium">{t.backupDigestHeader}</th>
                  <th className="pb-2.5 px-2.5 first:ps-0 last:pe-0 text-end font-medium">{t.colManifest}</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-paper-border-soft dark:divide-obsidian-border-soft">
                {backups.map((b) => (
                  <tr key={b.id}>
                    <td className="py-3 px-2.5 first:ps-0 last:pe-0 text-start font-medium text-paper-ink dark:text-obsidian-ink">
                      {b.deviceName}
                      <span className="bidi-ltr block text-start font-mono text-xs font-normal text-paper-ink-muted dark:text-obsidian-ink-muted">
                        {b.filename}
                      </span>
                    </td>
                    <td className="py-3 px-2.5 first:ps-0 last:pe-0 text-start text-paper-ink-secondary dark:text-obsidian-ink-secondary capitalize">{b.scope}</td>
                    <td className="py-3 px-2.5 first:ps-0 last:pe-0 text-end font-mono tabular-nums text-paper-ink-secondary dark:text-obsidian-ink-secondary">
                      <span className="bidi-ltr">{formatBytes(b.lengthBytes)}</span>
                    </td>
                    <td className="py-3 px-2.5 first:ps-0 last:pe-0 text-start font-mono text-xs text-paper-ink-muted dark:text-obsidian-ink-muted">
                      <span className="bidi-ltr">{b.sha256.slice(0, 16)}…</span>
                    </td>
                    <td className="py-3 px-2.5 first:ps-0 last:pe-0 text-end">
                      <div className="inline-flex items-center gap-1.5">
                        <button
                          type="button"
                          onClick={() => downloadManifest(b)}
                          className="inline-flex min-h-[36px] items-center gap-1 rounded-md border border-paper-border-strong px-2.5 py-1.5 font-medium text-paper-ink hover:bg-paper-hover transition-colors duration-150 dark:border-obsidian-border-strong dark:text-obsidian-ink dark:hover:bg-obsidian-hover"
                        >
                          <Download className="h-3.5 w-3.5" aria-hidden="true" />
                          JSON
                        </button>
                        <button
                          type="button"
                          aria-label={`${t.actionDelete} ${b.filename}`}
                          onClick={() => onDeleteBackup(b.id)}
                          className="inline-flex h-9 w-9 items-center justify-center rounded-md border border-paper-border-strong text-paper-ink-muted hover:border-status-err-border hover:text-status-err-ink transition-colors duration-150 dark:border-obsidian-border-strong dark:text-obsidian-ink-muted dark:hover:border-status-err-dark-border dark:hover:text-status-err-dark-ink"
                        >
                          <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                        </button>
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>
    </div>
  );
}
