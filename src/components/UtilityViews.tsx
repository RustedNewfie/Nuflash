import { AlertTriangle, CheckCircle2, Heart, Languages, LayoutGrid, Moon, Play, SlidersHorizontal, Star, Sun, XCircle } from 'lucide-react';
import { useState } from 'react';
import corpusData from '../../tests/corpus/firmware_corpus.json';
import { NUFLASH_ICON_URL } from '../assets/media';
import { APP_VERSION } from '../data/catalog';
import { evaluateCorpus } from '../data/flasherEngine';
import { LANGUAGES, type UiStrings } from '../i18n/languages';
import type { BaudRate, CorpusCase, ThemeMode } from '../types/nuflash';
import { InfoTooltip } from './InfoTooltip';

interface CorpusViewProps {
  t: UiStrings;
}

export function CorpusView({ t }: CorpusViewProps) {
  const cases = corpusData as CorpusCase[];
  const [summary, setSummary] = useState<ReturnType<typeof evaluateCorpus> | null>(null);
  const [runCount, setRunCount] = useState(0);

  function handleRunCorpus() {
    setSummary(evaluateCorpus(cases));
    setRunCount((c) => c + 1);
  }

  const rows = summary
    ? summary.results
    : cases.map((c) => ({ id: c.id, ok: false, expected: c.expect_valid, actual: false }));

  return (
    <div className="space-y-6">
      <section className="rounded-xl border border-paper-border bg-paper-surface p-6 dark:border-obsidian-border dark:bg-obsidian-surface space-y-5">
        <div className="flex flex-wrap items-start justify-between gap-4">
          <div className="space-y-1">
            <h1 className="text-2xl font-semibold tracking-tight text-paper-ink dark:text-obsidian-ink">
              {t.corpusTitle}
            </h1>
            <p className="text-sm text-paper-ink-secondary dark:text-obsidian-ink-secondary">
              {t.corpusSubtitle}
            </p>
          </div>
          <button
            type="button"
            onClick={handleRunCorpus}
            className="inline-flex min-h-[42px] items-center gap-2 rounded-lg bg-paper-accent px-4 py-2 text-xs font-semibold text-white hover:bg-paper-accent-hover transition-colors duration-150 whitespace-nowrap dark:bg-obsidian-accent dark:text-obsidian-accent-ink dark:hover:bg-obsidian-accent-hover"
          >
            <Play className="h-3.5 w-3.5" aria-hidden="true" />
            {t.actionRunCorpus}
          </button>
        </div>

        <div
          aria-live="polite"
          className="grid gap-4 sm:grid-cols-3 border-y border-paper-border-soft py-4 dark:border-obsidian-border-soft"
        >
          <div>
            <p className="text-xs text-paper-ink-muted dark:text-obsidian-ink-muted">{t.corpusCases}</p>
            <p className="mt-1 font-mono text-2xl font-semibold tabular-nums text-paper-ink dark:text-obsidian-ink">
              {summary ? summary.total : cases.length}
            </p>
          </div>
          <div>
            <p className="text-xs text-paper-ink-muted dark:text-obsidian-ink-muted">{t.corpusPassed}</p>
            <p className="mt-1 font-mono text-2xl font-semibold tabular-nums text-status-ok-ink dark:text-status-ok-dark-ink">
              {summary ? summary.passed : '—'}
            </p>
          </div>
          <div>
            <p className="text-xs text-paper-ink-muted dark:text-obsidian-ink-muted">{t.corpusFailed}</p>
            <p className="mt-1 font-mono text-2xl font-semibold tabular-nums text-status-err-ink dark:text-status-err-dark-ink">
              {summary ? summary.failed : '—'}
            </p>
          </div>
        </div>

        {runCount > 0 && (
          <p className="text-xs text-paper-ink-muted dark:text-obsidian-ink-muted tabular-nums">
            Last run #{runCount} evaluated {cases.length} fixtures.
          </p>
        )}

        <div className="overflow-x-auto">
          <table className="w-full text-start text-xs">
            <thead>
              <tr className="border-b border-paper-border-soft text-paper-ink-muted dark:border-obsidian-border-soft dark:text-obsidian-ink-muted">
                <th className="pb-2.5 px-2.5 first:ps-0 last:pe-0 text-start font-medium">{t.colFixtureId}</th>
                <th className="pb-2.5 px-2.5 first:ps-0 last:pe-0 text-start font-medium">{t.colExpected}</th>
                <th className="pb-2.5 px-2.5 first:ps-0 last:pe-0 text-start font-medium">{t.colActual}</th>
                <th className="pb-2.5 px-2.5 first:ps-0 last:pe-0 text-end font-medium">{t.colStatus}</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-paper-border-soft dark:divide-obsidian-border-soft">
              {rows.map((r) => (
                <tr key={r.id}>
                  <td className="py-3 px-2.5 first:ps-0 last:pe-0 text-start font-mono text-paper-ink dark:text-obsidian-ink">
                    <span className="bidi-ltr">{r.id}</span>
                  </td>
                  <td className="py-3 px-2.5 first:ps-0 last:pe-0 text-start text-paper-ink-secondary dark:text-obsidian-ink-secondary">
                    {r.expected ? t.statusAccept : t.statusReject}
                  </td>
                  <td className="py-3 px-2.5 first:ps-0 last:pe-0 text-start text-paper-ink-secondary dark:text-obsidian-ink-secondary">
                    {summary ? (r.actual ? t.statusAccept : t.statusReject) : t.statusPending}
                  </td>
                  <td className="py-3 px-2.5 first:ps-0 last:pe-0 text-end">
                    {!summary ? (
                      <span className="text-paper-ink-muted dark:text-obsidian-ink-muted">{t.statusReady}</span>
                    ) : r.ok ? (
                      <span className="inline-flex items-center gap-1 font-medium text-status-ok-ink dark:text-status-ok-dark-ink">
                        <CheckCircle2 className="h-3.5 w-3.5" aria-hidden="true" />
                        {t.statusPass}
                      </span>
                    ) : (
                      <span className="inline-flex items-center gap-1 font-medium text-status-err-ink dark:text-status-err-dark-ink">
                        <XCircle className="h-3.5 w-3.5" aria-hidden="true" />
                        {t.statusFail}
                      </span>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </section>

      <section className="rounded-xl border border-paper-border bg-paper-surface p-6 dark:border-obsidian-border dark:bg-obsidian-surface space-y-3">
        <h2 className="text-base font-semibold text-paper-ink dark:text-obsidian-ink">
          Multi-Target Release Parity & macOS .dmg
        </h2>
        <p className="text-xs text-paper-ink-secondary dark:text-obsidian-ink-secondary">
          Configured in <span className="bidi-ltr font-mono">.github/workflows/release.yml</span> and <span className="bidi-ltr font-mono">scripts/build-macos-dmg.sh</span>.
        </p>
        <div className="grid gap-2 sm:grid-cols-2 lg:grid-cols-3 font-mono text-xs text-paper-ink dark:text-obsidian-ink">
          {[
            'aarch64-apple-darwin (.dmg)',
            'x86_64-apple-darwin (.dmg)',
            'x86_64-unknown-linux-gnu (.tar.gz)',
            'aarch64-unknown-linux-gnu (.tar.gz)',
            'x86_64-pc-windows-msvc (.zip)',
            'aarch64-pc-windows-msvc (.zip)',
          ].map((target) => (
            <div
              key={target}
              className="bidi-ltr text-start rounded-lg border border-paper-border-soft bg-paper-subtle px-3 py-2 dark:border-obsidian-border-soft dark:bg-console-well"
            >
              {target}
            </div>
          ))}
        </div>
      </section>
    </div>
  );
}

export interface SettingsValues {
  theme: ThemeMode;
  language: string;
  tooltipsEnabled: boolean;
  defaultBaudRate: BaudRate;
  defaultVerify: boolean;
}

const DEFAULT_SETTINGS: SettingsValues = {
  theme: 'paper-light',
  language: 'en',
  tooltipsEnabled: true,
  defaultBaudRate: 921600,
  defaultVerify: true,
};

interface SettingsViewProps {
  t: UiStrings;
  values: SettingsValues;
  onApply: (next: SettingsValues) => void;
  onSaveDefault: (next: SettingsValues) => void;
  onClose?: () => void;
}

export function SettingsView({
  t,
  values,
  onApply,
  onSaveDefault,
  onClose,
}: SettingsViewProps) {
  const [draft, setDraft] = useState<SettingsValues>(values);

  const secondaryBtn =
    'inline-flex min-h-[34px] items-center border border-paper-border-strong bg-paper-surface px-4 py-1.5 text-xs font-medium text-paper-ink hover:bg-paper-hover transition-colors duration-150 dark:border-obsidian-border-strong dark:bg-obsidian-surface dark:text-obsidian-ink dark:hover:bg-obsidian-hover';
  const primaryBtn =
    'inline-flex min-h-[34px] items-center border border-black bg-black px-4 py-1.5 text-xs font-bold text-white hover:opacity-90 transition-opacity duration-150 dark:border-white dark:bg-white dark:text-black';

  return (
    <div className="space-y-5 text-sm text-paper-ink dark:text-obsidian-ink">
      {/* Section 1: Language */}
      <section className="space-y-2.5">
        <div className="flex items-center gap-2">
          <Languages className="h-4 w-4 shrink-0" aria-hidden="true" />
          <h3 className="text-[17px] font-normal text-paper-ink dark:text-obsidian-ink">
            {t.labelLanguage}
          </h3>
        </div>
        <p className="text-xs text-paper-ink-secondary dark:text-obsidian-ink-secondary">
          {t.settingsLanguageHint}
        </p>
        <div className="flex flex-wrap items-center gap-2.5 pt-1">
          <label htmlFor="settings-language" className="text-sm text-paper-ink dark:text-obsidian-ink">
            {t.appLanguage}
          </label>
          <span aria-hidden="true" className="text-base leading-none">
            {LANGUAGES.find((l) => l.code === draft.language)?.flag}
          </span>
          <select
            id="settings-language"
            value={draft.language}
            onChange={(e) => setDraft((prev) => ({ ...prev, language: e.target.value }))}
            className="min-h-[34px] min-w-[220px] border border-paper-border-strong bg-paper-surface px-3 py-1 text-sm text-paper-ink dark:border-obsidian-border-strong dark:bg-obsidian-surface dark:text-obsidian-ink"
          >
            {LANGUAGES.map((lang) => (
              <option key={lang.code} value={lang.code}>
                {lang.flag} {lang.nativeName} — {lang.name} ({lang.code}){lang.rtl ? ' · RTL' : ''}
              </option>
            ))}
          </select>
          <InfoTooltip text={t.tipLanguage} enabled={draft.tooltipsEnabled} ariaLabel={t.tooltipInfoLabel} />
        </div>
      </section>

      <hr className="border-paper-border dark:border-obsidian-border-strong" />

      {/* Section 2: Appearance & Theme */}
      <section className="space-y-2.5">
        <div className="flex items-center gap-2">
          <LayoutGrid className="h-4 w-4 shrink-0" aria-hidden="true" />
          <h3 className="text-[17px] font-normal text-paper-ink dark:text-obsidian-ink">
            {t.appearanceTheme}
          </h3>
        </div>
        <p className="text-xs text-paper-ink-secondary dark:text-obsidian-ink-secondary">
          {t.appearanceHint}
        </p>
        <div className="flex flex-wrap items-center gap-2.5 pt-1" role="group" aria-label={t.labelTheme}>
          <button
            type="button"
            aria-pressed={draft.theme === 'paper-light'}
            onClick={() => setDraft((prev) => ({ ...prev, theme: 'paper-light' }))}
            className={`inline-flex min-h-[34px] items-center gap-2 border px-3.5 py-1.5 text-xs transition-colors duration-150 ${
              draft.theme === 'paper-light'
                ? 'border-black bg-black font-bold text-white dark:border-white dark:bg-white dark:text-black'
                : 'border-paper-border-strong bg-paper-surface font-medium text-paper-ink hover:bg-paper-hover dark:border-obsidian-border-strong dark:bg-obsidian-surface dark:text-obsidian-ink dark:hover:bg-obsidian-hover'
            }`}
          >
            <Sun className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
            <span>{t.themePaperLight}</span>
          </button>
          <button
            type="button"
            aria-pressed={draft.theme === 'obsidian-dark'}
            onClick={() => setDraft((prev) => ({ ...prev, theme: 'obsidian-dark' }))}
            className={`inline-flex min-h-[34px] items-center gap-2 border px-3.5 py-1.5 text-xs transition-colors duration-150 ${
              draft.theme === 'obsidian-dark'
                ? 'border-black bg-black font-bold text-white dark:border-white dark:bg-white dark:text-black'
                : 'border-paper-border-strong bg-paper-surface font-medium text-paper-ink hover:bg-paper-hover dark:border-obsidian-border-strong dark:bg-obsidian-surface dark:text-obsidian-ink dark:hover:bg-obsidian-hover'
            }`}
          >
            <Moon className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
            <span>{t.themeObsidianDark}</span>
          </button>
          <InfoTooltip text={t.tipTheme} enabled={draft.tooltipsEnabled} ariaLabel={t.tooltipInfoLabel} />
        </div>
      </section>

      <hr className="border-paper-border dark:border-obsidian-border-strong" />

      {/* Section 3: Flashing & Behavior */}
      <section className="space-y-3">
        <div className="flex items-center gap-2">
          <SlidersHorizontal className="h-4 w-4 shrink-0" aria-hidden="true" />
          <h3 className="text-[17px] font-normal text-paper-ink dark:text-obsidian-ink">
            {t.settingsDefaultsTitle}
          </h3>
        </div>
        <div className="flex flex-wrap items-center gap-2.5">
          <label htmlFor="settings-baud" className="text-sm text-paper-ink dark:text-obsidian-ink">
            {t.labelBaudRate}:
          </label>
          <select
            id="settings-baud"
            value={draft.defaultBaudRate}
            onChange={(e) =>
              setDraft((prev) => ({ ...prev, defaultBaudRate: Number(e.target.value) as BaudRate }))
            }
            className="bidi-ltr min-h-[34px] min-w-[120px] border border-paper-border-strong bg-paper-surface px-3 py-1 font-mono text-sm tabular-nums text-paper-ink dark:border-obsidian-border-strong dark:bg-obsidian-surface dark:text-obsidian-ink"
          >
            <option value={921600}>921600</option>
            <option value={460800}>460800</option>
            <option value={115200}>115200</option>
          </select>
        </div>
        <div className="space-y-2">
          <label className="flex items-center gap-2 text-sm text-paper-ink dark:text-obsidian-ink cursor-pointer">
            <input
              type="checkbox"
              checked={draft.tooltipsEnabled}
              onChange={(e) => setDraft((prev) => ({ ...prev, tooltipsEnabled: e.target.checked }))}
              className="h-4 w-4 accent-black dark:accent-white"
            />
            <span>{t.labelTooltips}</span>
          </label>
          <label className="flex items-center gap-2 text-sm text-paper-ink dark:text-obsidian-ink cursor-pointer">
            <input
              type="checkbox"
              checked={draft.defaultVerify}
              onChange={(e) => setDraft((prev) => ({ ...prev, defaultVerify: e.target.checked }))}
              className="h-4 w-4 accent-black dark:accent-white"
            />
            <span>{t.settingsAlwaysVerify}</span>
          </label>
        </div>
      </section>

      <div className="flex flex-wrap items-center gap-2 pt-2">
        <button type="button" onClick={() => onApply(draft)} className={secondaryBtn}>
          {t.actionApply}
        </button>
        <button type="button" onClick={() => onSaveDefault(draft)} className={primaryBtn}>
          {t.actionSaveDefault}
        </button>
        <button type="button" onClick={() => setDraft(DEFAULT_SETTINGS)} className={secondaryBtn}>
          {t.actionResetDefaults}
        </button>
        {onClose && (
          <button type="button" onClick={onClose} className={secondaryBtn}>
            {t.actionClose}
          </button>
        )}
      </div>
    </div>
  );
}

interface AboutViewProps {
  t: UiStrings;
  onClose?: () => void;
}

export function AboutView({ t, onClose }: AboutViewProps) {
  const linkClass =
    'text-[#007ACC] hover:underline dark:text-[#60AFFF]';

  return (
    <div className="space-y-4 text-sm text-paper-ink dark:text-obsidian-ink">
      <div className="flex items-center gap-3">
        <img
          src={NUFLASH_ICON_URL}
          alt="Nuflash app icon showing a Newfoundland dog holding a lightning bolt"
          referrerPolicy="no-referrer"
          className="h-12 w-12 shrink-0 border border-paper-border object-cover dark:border-obsidian-border-strong"
        />
        <div className="min-w-0">
          <h3 className="text-lg font-bold tracking-tight text-paper-ink dark:text-obsidian-ink">
            Nuflash - E-Ink Reader Firmware Flasher
          </h3>
          <p className="text-xs text-paper-ink-secondary dark:text-obsidian-ink-secondary">
            Version <span className="bidi-ltr font-mono">{APP_VERSION}</span> (MIT License)
          </p>
        </div>
      </div>

      <p className="text-sm leading-relaxed text-paper-ink dark:text-obsidian-ink">
        Cross-platform ESP32 e-ink reader firmware flasher with read-only backups, image validation, and guarded flashing.
      </p>

      <hr className="border-paper-border dark:border-obsidian-border-strong" />

      <dl className="space-y-2 text-sm">
        <div className="flex flex-wrap items-baseline gap-2">
          <dt className="text-paper-ink dark:text-obsidian-ink">Website:</dt>
          <dd>
            <a
              href="https://rustednewfie.github.io/"
              target="_blank"
              rel="noreferrer"
              className={`bidi-ltr ${linkClass}`}
            >
              RustedNewfie.github.io
            </a>
          </dd>
        </div>
        <div className="flex flex-wrap items-baseline gap-2">
          <dt className="text-paper-ink dark:text-obsidian-ink">E-mail:</dt>
          <dd>
            <a
              href="mailto:RustedNewfie@iCloud.com"
              className={`bidi-ltr ${linkClass}`}
            >
              RustedNewfie@iCloud.com
            </a>
          </dd>
        </div>
        <div className="flex flex-wrap items-baseline gap-2">
          <dt className="text-paper-ink dark:text-obsidian-ink">Icons:</dt>
          <dd>
            <a
              href="https://lucide.dev"
              target="_blank"
              rel="noreferrer"
              className={linkClass}
            >
              Lucide Icons (ISC)
            </a>
          </dd>
        </div>
        <div className="flex flex-wrap items-baseline gap-2">
          <dt className="text-paper-ink dark:text-obsidian-ink">Spec reference:</dt>
          <dd>
            <a
              href="https://github.com/crosspoint-reader/crosspoint-tools"
              target="_blank"
              rel="noreferrer"
              className={`bidi-ltr ${linkClass}`}
            >
              crosspoint-reader/crosspoint-tools
            </a>
          </dd>
        </div>
        <div className="flex flex-wrap items-baseline gap-2">
          <dt className="text-paper-ink dark:text-obsidian-ink">Companion apps:</dt>
          <dd className="flex flex-wrap items-center gap-2">
            <a
              href="https://github.com/RustedNewfie/Nuflow"
              target="_blank"
              rel="noreferrer"
              className={linkClass}
            >
              Nuflow
            </a>
            <span aria-hidden="true">·</span>
            <a
              href="https://github.com/RustedNewfie/Nufolio"
              target="_blank"
              rel="noreferrer"
              className={linkClass}
            >
              Nufolio
            </a>
            <span aria-hidden="true">·</span>
            <a
              href="https://github.com/RustedNewfie/Nuframe"
              target="_blank"
              rel="noreferrer"
              className={linkClass}
            >
              Nuframe
            </a>
          </dd>
        </div>
      </dl>

      <p className="flex items-start gap-2 text-xs leading-relaxed text-paper-accent-ink dark:text-obsidian-accent-text">
        <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" aria-hidden="true" />
        <span>{t.aboutDisclaimerBody}</span>
      </p>

      <div className="border border-paper-border-strong bg-paper-canvas p-4 space-y-3 dark:border-obsidian-border-strong dark:bg-obsidian-canvas">
        <p className="text-sm leading-relaxed text-paper-ink dark:text-obsidian-ink">
          Financial support is never expected. A star on GitHub helps more people discover Nuflash and makes a real difference to its development.
        </p>
        <a
          href="https://github.com/RustedNewfie/Nuflash"
          target="_blank"
          rel="noreferrer"
          className="inline-flex min-h-[34px] items-center gap-2 border border-black bg-black px-3.5 py-1.5 text-xs font-bold text-white hover:opacity-90 transition-opacity duration-150 dark:border-white dark:bg-white dark:text-black"
        >
          <Star className="h-3.5 w-3.5 fill-current" aria-hidden="true" />
          <span>Star Nuflash on GitHub</span>
        </a>
      </div>

      <p className="flex items-center gap-1.5 text-sm text-paper-ink dark:text-obsidian-ink">
        <span>Made with</span>
        <Heart className="h-3.5 w-3.5 fill-[#DC2626] text-[#DC2626] dark:fill-[#F87171] dark:text-[#F87171]" aria-label="love" />
        <span>by RustedNewfie</span>
      </p>

      {onClose && (
        <div>
          <button
            type="button"
            onClick={onClose}
            className="inline-flex min-h-[34px] items-center border border-paper-border-strong bg-paper-surface px-4 py-1.5 text-xs font-medium text-paper-ink hover:bg-paper-hover transition-colors duration-150 dark:border-obsidian-border-strong dark:bg-obsidian-surface dark:text-obsidian-ink dark:hover:bg-obsidian-hover"
          >
            Close
          </button>
        </div>
      )}
    </div>
  );
}
