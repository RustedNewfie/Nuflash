import { Cpu, ExternalLink, Search, Wrench } from 'lucide-react';
import { useMemo, useState } from 'react';
import { DESK_HERO_URL } from '../assets/media';
import { DEFAULT_PARTITION_MAP, DEVICES, FIRMWARES, SPEC_REFERENCES } from '../data/catalog';
import { chipLabel, formatHexOffset } from '../data/flasherEngine';
import type { UiStrings } from '../i18n/languages';
import type { ChipFamily } from '../types/nuflash';

interface DevicesViewProps {
  t: UiStrings;
  onSelectForFlash: (deviceId: string) => void;
}

export function DevicesView({ t, onSelectForFlash }: DevicesViewProps) {
  const [chipFilter, setChipFilter] = useState<'all' | ChipFamily>('all');
  const [query, setQuery] = useState('');

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return DEVICES.filter((d) => {
      if (chipFilter !== 'all' && d.chip !== chipFilter) return false;
      if (!q) return true;
      return (
        d.name.toLowerCase().includes(q) ||
        d.manufacturer.toLowerCase().includes(q) ||
        d.displaySpec.toLowerCase().includes(q)
      );
    });
  }, [chipFilter, query]);

  return (
    <div className="space-y-6">
      {/* Studio Hardware Header */}
      <div className="grid gap-6 rounded-xl border border-paper-border bg-paper-surface overflow-hidden dark:border-obsidian-border dark:bg-obsidian-surface md:grid-cols-12 items-stretch">
        <div className="p-6 md:col-span-7 flex flex-col justify-center space-y-3">
          <h1 className="text-2xl font-semibold tracking-tight text-paper-ink dark:text-obsidian-ink">
            {t.devicesTitle}
          </h1>
          <p className="text-sm leading-relaxed text-paper-ink-secondary dark:text-obsidian-ink-secondary">
            {t.devicesSubtitle}
          </p>
          <a
            href="https://crosspointreader.com/devices"
            target="_blank"
            rel="noreferrer"
            className="inline-flex w-fit items-center gap-1.5 text-xs font-medium text-paper-accent hover:underline dark:text-obsidian-accent"
          >
            <span className="bidi-ltr">crosspointreader.com/devices</span>
            <ExternalLink className="h-3.5 w-3.5" aria-hidden="true" />
          </a>
        </div>
        <div className="md:col-span-5 min-h-[180px] bg-paper-selected dark:bg-obsidian-subtle">
          <img
            src={DESK_HERO_URL}
            alt="Compact ESP32 e-ink reader connected via braided USB-C cable to a laptop"
            referrerPolicy="no-referrer"
            className="h-full w-full object-cover"
          />
        </div>
      </div>

      {/* Filter Bar */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div
          role="group"
          aria-label={t.ariaFilterReadersChip}
          className="flex flex-wrap items-center gap-1 rounded-lg bg-paper-selected p-1 dark:bg-obsidian-hover"
        >
          {(['all', 'esp32-c3', 'esp32-s3', 'esp32-s31'] as const).map((chip) => (
            <button
              key={chip}
              type="button"
              aria-pressed={chipFilter === chip}
              onClick={() => setChipFilter(chip)}
              className={`min-h-[36px] rounded-md px-3 py-1.5 text-xs font-medium whitespace-nowrap transition-colors duration-150 ${
                chipFilter === chip
                  ? 'bg-paper-surface text-paper-ink shadow-xs dark:bg-obsidian-selected dark:text-obsidian-ink'
                  : 'text-paper-ink-secondary hover:text-paper-ink dark:text-obsidian-ink-secondary dark:hover:text-obsidian-ink'
              }`}
            >
              {chip === 'all' ? t.filterAllChips : <span className="bidi-ltr">{chipLabel(chip)}</span>}
            </button>
          ))}
        </div>

        <label className="relative w-full sm:w-64">
          <Search className="pointer-events-none absolute start-3 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-paper-ink-muted dark:text-obsidian-ink-muted" aria-hidden="true" />
          <input
            type="search"
            value={query}
            aria-label={t.labelSearchReaders}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t.filterReadersPlaceholder}
            className="w-full min-h-[40px] rounded-lg border border-paper-border-strong bg-paper-surface py-2 ps-9 pe-3 text-xs text-paper-ink dark:border-obsidian-border-strong dark:bg-obsidian-surface dark:text-obsidian-ink"
          />
        </label>
      </div>

      {/* Devices Grid */}
      {filtered.length === 0 ? (
        <div
          role="status"
          className="flex flex-col items-center justify-center gap-3 rounded-xl border border-dashed border-paper-border-strong bg-paper-surface p-10 text-center dark:border-obsidian-border-strong dark:bg-obsidian-surface"
        >
          <p className="text-sm text-paper-ink-secondary dark:text-obsidian-ink-secondary">
            {t.noResultsFound}
          </p>
          <button
            type="button"
            onClick={() => {
              setQuery('');
              setChipFilter('all');
            }}
            className="min-h-[38px] rounded-lg border border-paper-border-strong px-4 py-1.5 text-xs font-medium text-paper-ink hover:bg-paper-hover dark:border-obsidian-border-strong dark:text-obsidian-ink dark:hover:bg-obsidian-hover transition-colors duration-150"
          >
            {t.clearFilters}
          </button>
        </div>
      ) : (
        <div className="grid gap-4 md:grid-cols-2">
          {filtered.map((d) => (
            <article
              key={d.id}
              className="flex flex-col justify-between rounded-xl border border-paper-border bg-paper-surface p-5 dark:border-obsidian-border dark:bg-obsidian-surface space-y-3"
            >
              <div className="space-y-2">
                <div className="flex items-start justify-between gap-2">
                  <div>
                    <p className="text-xs text-paper-ink-muted dark:text-obsidian-ink-muted">
                      {d.manufacturer} · <span className="bidi-ltr">{chipLabel(d.chip)}</span> · <span className="bidi-ltr">{d.flashSizeMb} MB</span> Flash
                    </p>
                    <h2 className="text-base font-semibold text-paper-ink dark:text-obsidian-ink">
                      {d.name}
                    </h2>
                  </div>
                  <Cpu className="h-4 w-4 shrink-0 text-paper-ink-muted dark:text-obsidian-ink-muted" aria-hidden="true" />
                </div>
                <p className="text-xs text-paper-ink-secondary dark:text-obsidian-ink-secondary">
                  {d.displaySpec} · {d.psram}
                </p>
                <p className="text-xs leading-relaxed text-paper-ink-secondary dark:text-obsidian-ink-secondary">
                  <strong className="text-paper-ink dark:text-obsidian-ink">Boot:</strong> {d.bootSequence}
                </p>
              </div>

              <div className="flex items-center justify-between border-t border-paper-border-soft pt-3 dark:border-obsidian-border-soft">
                <span className="bidi-ltr font-mono text-xs text-paper-ink-muted dark:text-obsidian-ink-muted truncate pe-2">
                  {d.usbPortHint}
                </span>
                <button
                  type="button"
                  onClick={() => onSelectForFlash(d.id)}
                  className="shrink-0 min-h-[36px] text-xs font-semibold text-paper-accent hover:underline whitespace-nowrap dark:text-obsidian-accent"
                >
                  {t.actionSelectInFlash}
                </button>
              </div>
            </article>
          ))}
        </div>
      )}
    </div>
  );
}

interface FirmwaresViewProps {
  t: UiStrings;
  onSelectForFlash: (firmwareId: string) => void;
}

export function FirmwaresView({ t, onSelectForFlash }: FirmwaresViewProps) {
  const [chipFilter, setChipFilter] = useState<'all' | ChipFamily>('all');
  const [query, setQuery] = useState('');

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return FIRMWARES.filter((fw) => {
      if (chipFilter !== 'all' && !fw.supportedChips.includes(chipFilter)) return false;
      if (!q) return true;
      return (
        fw.name.toLowerCase().includes(q) ||
        fw.maintainer.toLowerCase().includes(q) ||
        fw.highlights.toLowerCase().includes(q)
      );
    });
  }, [chipFilter, query]);

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-end justify-between gap-4">
        <div>
          <h1 className="text-2xl font-semibold tracking-tight text-paper-ink dark:text-obsidian-ink">
            {t.firmwaresTitle}
          </h1>
          <p className="mt-1 text-sm text-paper-ink-secondary dark:text-obsidian-ink-secondary">
            {t.firmwaresSubtitle}
          </p>
        </div>

        <label className="relative w-full sm:w-64">
          <Search className="pointer-events-none absolute start-3 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-paper-ink-muted dark:text-obsidian-ink-muted" aria-hidden="true" />
          <input
            type="search"
            value={query}
            aria-label={t.labelSearchFirmwares}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t.filterFirmwaresPlaceholder}
            className="w-full min-h-[40px] rounded-lg border border-paper-border-strong bg-paper-surface py-2 ps-9 pe-3 text-xs text-paper-ink dark:border-obsidian-border-strong dark:bg-obsidian-surface dark:text-obsidian-ink"
          />
        </label>
      </div>

      <div
        role="group"
        aria-label={t.ariaFilterFirmwaresChip}
        className="flex flex-wrap items-center gap-1 w-fit rounded-lg bg-paper-selected p-1 dark:bg-obsidian-hover"
      >
        {(['all', 'esp32-c3', 'esp32-s3', 'esp32-s31'] as const).map((chip) => (
          <button
            key={chip}
            type="button"
            aria-pressed={chipFilter === chip}
            onClick={() => setChipFilter(chip)}
            className={`min-h-[36px] rounded-md px-3 py-1.5 text-xs font-medium whitespace-nowrap transition-colors duration-150 ${
              chipFilter === chip
                ? 'bg-paper-surface text-paper-ink shadow-xs dark:bg-obsidian-selected dark:text-obsidian-ink'
                : 'text-paper-ink-secondary hover:text-paper-ink dark:text-obsidian-ink-secondary dark:hover:text-obsidian-ink'
            }`}
          >
            {chip === 'all' ? t.filterAllChips : <span className="bidi-ltr">{chipLabel(chip)}</span>}
          </button>
        ))}
      </div>

      {filtered.length === 0 ? (
        <div
          role="status"
          className="flex flex-col items-center justify-center gap-3 rounded-xl border border-dashed border-paper-border-strong bg-paper-surface p-10 text-center dark:border-obsidian-border-strong dark:bg-obsidian-surface"
        >
          <p className="text-sm text-paper-ink-secondary dark:text-obsidian-ink-secondary">
            {t.noResultsFound}
          </p>
          <button
            type="button"
            onClick={() => {
              setQuery('');
              setChipFilter('all');
            }}
            className="min-h-[38px] rounded-lg border border-paper-border-strong px-4 py-1.5 text-xs font-medium text-paper-ink hover:bg-paper-hover dark:border-obsidian-border-strong dark:text-obsidian-ink dark:hover:bg-obsidian-hover transition-colors duration-150"
          >
            {t.clearFilters}
          </button>
        </div>
      ) : (
        <div className="grid gap-4 md:grid-cols-2 lg:grid-cols-3">
          {filtered.map((fw) => (
            <article
              key={fw.id}
              className="flex flex-col justify-between rounded-xl border border-paper-border bg-paper-surface p-5 dark:border-obsidian-border dark:bg-obsidian-surface space-y-4"
            >
              <div className="space-y-2">
                <p className="text-xs text-paper-ink-muted dark:text-obsidian-ink-muted">
                  {fw.channel} · <span className="bidi-ltr">{fw.layoutMode}</span>
                </p>
                <h2 className="text-base font-semibold text-paper-ink dark:text-obsidian-ink">
                  {fw.name}
                </h2>
                <p className="text-xs leading-relaxed text-paper-ink-secondary dark:text-obsidian-ink-secondary">
                  {fw.highlights}
                </p>
                <p className="bidi-ltr text-start font-mono text-xs text-paper-ink-secondary dark:text-obsidian-ink-secondary">
                  {fw.supportedChips.map(chipLabel).join(' · ')} ·{' '}
                  {fw.defaultSegments.map((s) => formatHexOffset(s.offset)).join(', ')}
                </p>
              </div>

              <div className="flex items-center justify-between border-t border-paper-border-soft pt-3 dark:border-obsidian-border-soft">
                <a
                  href={fw.repoUrl}
                  target="_blank"
                  rel="noreferrer"
                  className="inline-flex min-h-[36px] items-center gap-1 text-xs text-paper-ink-secondary hover:text-paper-ink dark:text-obsidian-ink-secondary dark:hover:text-obsidian-ink transition-colors duration-150"
                >
                  {fw.maintainer}
                  <ExternalLink className="h-3 w-3" aria-hidden="true" />
                </a>
                <button
                  type="button"
                  onClick={() => onSelectForFlash(fw.id)}
                  className="min-h-[36px] text-xs font-semibold text-paper-accent hover:underline dark:text-obsidian-accent"
                >
                  {t.actionUsePreset}
                </button>
              </div>
            </article>
          ))}
        </div>
      )}
    </div>
  );
}

interface DebugViewProps {
  t: UiStrings;
}

export function DebugView({ t }: DebugViewProps) {
  const [repairLog, setRepairLog] = useState<string | null>(null);

  function runRepairPreview() {
    setRepairLog(
      'Preview repair check completed: bootloader (0x000000), partitions (0x008000), nvs (0x009000), and otadata (0x00E000) match the 16 MB crosspointreader.com/debug layout.',
    );
  }

  return (
    <div className="space-y-6">
      <section className="rounded-xl border border-paper-border bg-paper-surface p-6 dark:border-obsidian-border dark:bg-obsidian-surface space-y-5">
        <div className="flex flex-wrap items-start justify-between gap-4">
          <div className="space-y-1">
            <h1 className="text-2xl font-semibold tracking-tight text-paper-ink dark:text-obsidian-ink">
              {t.debugTitle}
            </h1>
            <p className="text-sm text-paper-ink-secondary dark:text-obsidian-ink-secondary">
              {t.debugSubtitle}
            </p>
          </div>
          <button
            type="button"
            onClick={runRepairPreview}
            className="inline-flex min-h-[42px] items-center gap-2 rounded-lg bg-paper-accent px-4 py-2 text-xs font-semibold text-white hover:bg-paper-accent-hover transition-colors duration-150 whitespace-nowrap dark:bg-obsidian-accent dark:text-obsidian-accent-ink dark:hover:bg-obsidian-accent-hover"
          >
            <Wrench className="h-3.5 w-3.5" aria-hidden="true" />
            {t.actionValidateRepair}
          </button>
        </div>

        <div aria-live="polite">
          {repairLog && (
            <div className="nf-view-enter rounded-lg border border-status-ok-border bg-status-ok-bg px-4 py-3 text-xs text-status-ok-ink dark:border-status-ok-ink dark:bg-status-ok-dark-bg dark:text-status-ok-dark-ink">
              {repairLog}
            </div>
          )}
        </div>

        <div className="overflow-x-auto">
          <table className="w-full text-start text-xs">
            <thead>
              <tr className="border-b border-paper-border-soft text-paper-ink-muted dark:border-obsidian-border-soft dark:text-obsidian-ink-muted">
                <th className="pb-2.5 px-2.5 first:ps-0 last:pe-0 text-start font-medium">{t.colPartition}</th>
                <th className="pb-2.5 px-2.5 first:ps-0 last:pe-0 text-start font-medium">{t.colType}</th>
                <th className="pb-2.5 px-2.5 first:ps-0 last:pe-0 text-start font-medium">{t.colOffset}</th>
                <th className="pb-2.5 px-2.5 first:ps-0 last:pe-0 text-end font-medium">{t.colSize}</th>
                <th className="pb-2.5 px-2.5 first:ps-0 last:pe-0 text-start font-medium">{t.colPurpose}</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-paper-border-soft dark:divide-obsidian-border-soft">
              {DEFAULT_PARTITION_MAP.map((p) => (
                <tr key={p.name}>
                  <td className="py-3 px-2.5 first:ps-0 last:pe-0 text-start font-medium text-paper-ink dark:text-obsidian-ink">
                    <span className="bidi-ltr">{p.name}</span>
                  </td>
                  <td className="py-3 px-2.5 first:ps-0 last:pe-0 text-start text-paper-ink-muted dark:text-obsidian-ink-muted">{p.type}</td>
                  <td className="py-3 px-2.5 first:ps-0 last:pe-0 text-start font-mono tabular-nums text-paper-accent dark:text-obsidian-accent-hover">
                    <span className="bidi-ltr">{p.offset}</span>
                  </td>
                  <td className="py-3 px-2.5 first:ps-0 last:pe-0 text-end font-mono tabular-nums text-paper-ink-secondary dark:text-obsidian-ink-secondary">
                    <span className="bidi-ltr">{p.size}</span>
                  </td>
                  <td className="py-3 px-2.5 first:ps-0 last:pe-0 text-start text-paper-ink-secondary dark:text-obsidian-ink-secondary">{p.note}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </section>

      <section className="rounded-xl border border-paper-border bg-paper-surface p-6 dark:border-obsidian-border dark:bg-obsidian-surface space-y-4">
        <h2 className="text-base font-semibold text-paper-ink dark:text-obsidian-ink">
          {t.labelUpstreamSpecs}
        </h2>
        <div className="divide-y divide-paper-border-soft dark:divide-obsidian-border-soft">
          {SPEC_REFERENCES.map((ref) => (
            <a
              key={ref.url}
              href={ref.url}
              target="_blank"
              rel="noreferrer"
              className="group flex flex-wrap items-center justify-between gap-2 py-3 text-xs hover:bg-paper-hover/60 dark:hover:bg-obsidian-hover/40 rounded-md px-2 -mx-2 transition-colors duration-150"
            >
              <div>
                <p className="font-medium text-paper-ink group-hover:text-paper-accent dark:text-obsidian-ink dark:group-hover:text-obsidian-accent transition-colors duration-150">
                  {ref.title}
                </p>
                <p className="text-paper-ink-muted dark:text-obsidian-ink-muted">{ref.role}</p>
              </div>
              <span className="bidi-ltr inline-flex items-center gap-1 font-mono text-xs text-paper-accent dark:text-obsidian-accent">
                {new URL(ref.url).hostname}
                <ExternalLink className="h-3 w-3 shrink-0" aria-hidden="true" />
              </span>
            </a>
          ))}
        </div>
      </section>
    </div>
  );
}
