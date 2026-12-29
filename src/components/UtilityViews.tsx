import { CheckCircle2, Globe, Moon, Play, ShieldAlert, Sun, XCircle } from 'lucide-react';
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

interface SettingsViewProps {
  t: UiStrings;
  theme: ThemeMode;
  onChangeTheme: (mode: ThemeMode) => void;
  language: string;
  onChangeLanguage: (code: string) => void;
  tooltipsEnabled: boolean;
  onToggleTooltips: (enabled: boolean) => void;
  defaultBaudRate: BaudRate;
  onChangeBaudRate: (baud: BaudRate) => void;
  defaultVerify: boolean;
  onToggleVerify: (enabled: boolean) => void;
}

export function SettingsView({
  t,
  theme,
  onChangeTheme,
  language,
  onChangeLanguage,
  tooltipsEnabled,
  onToggleTooltips,
  defaultBaudRate,
  onChangeBaudRate,
  defaultVerify,
  onToggleVerify,
}: SettingsViewProps) {
  return (
    <div className="space-y-6 max-w-3xl">
      <section className="rounded-xl border border-paper-border bg-paper-surface p-6 dark:border-obsidian-border dark:bg-obsidian-surface space-y-6">
        <div>
          <h1 className="text-2xl font-semibold tracking-tight text-paper-ink dark:text-obsidian-ink">
            {t.navSettings}
          </h1>
          <p className="mt-1 text-sm text-paper-ink-secondary dark:text-obsidian-ink-secondary">
            {t.settingsSubtitle}
          </p>
        </div>

        {/* 2 Theme Selector */}
        <div className="space-y-3 border-t border-paper-border-soft pt-5 dark:border-obsidian-border-soft">
          <div className="flex items-center gap-1">
            <h2 className="text-sm font-semibold text-paper-ink dark:text-obsidian-ink">
              {t.labelTheme}
            </h2>
            <InfoTooltip text={t.tipTheme} enabled={tooltipsEnabled} ariaLabel={t.tooltipInfoLabel} />
          </div>
          <div className="grid gap-3 sm:grid-cols-2" role="group" aria-label={t.labelTheme}>
            <button
              type="button"
              aria-pressed={theme === 'paper-light'}
              onClick={() => onChangeTheme('paper-light')}
              className={`flex min-h-[68px] items-center gap-3 rounded-xl border p-4 text-start transition-colors duration-150 ${
                theme === 'paper-light'
                  ? 'border-paper-accent bg-paper-accent-soft text-paper-ink dark:border-obsidian-accent dark:bg-obsidian-accent-soft dark:text-obsidian-ink'
                  : 'border-paper-border bg-paper-subtle text-paper-ink-secondary hover:border-paper-accent-border dark:border-obsidian-border dark:bg-obsidian-subtle dark:text-obsidian-ink-secondary dark:hover:border-obsidian-accent-border'
              }`}
            >
              <Sun className="h-5 w-5 shrink-0 text-paper-accent dark:text-obsidian-accent" aria-hidden="true" />
              <div>
                <p className="text-sm font-semibold">{t.themePaperLight}</p>
                <p className="text-xs text-paper-ink-muted dark:text-obsidian-ink-muted">{t.themePaperLightDesc}</p>
              </div>
            </button>
            <button
              type="button"
              aria-pressed={theme === 'obsidian-dark'}
              onClick={() => onChangeTheme('obsidian-dark')}
              className={`flex min-h-[68px] items-center gap-3 rounded-xl border p-4 text-start transition-colors duration-150 ${
                theme === 'obsidian-dark'
                  ? 'border-paper-accent bg-paper-accent-soft text-paper-ink dark:border-obsidian-accent dark:bg-obsidian-accent-soft dark:text-obsidian-ink'
                  : 'border-paper-border bg-paper-subtle text-paper-ink-secondary hover:border-paper-accent-border dark:border-obsidian-border dark:bg-obsidian-subtle dark:text-obsidian-ink-secondary dark:hover:border-obsidian-accent-border'
              }`}
            >
              <Moon className="h-5 w-5 shrink-0 text-paper-accent dark:text-obsidian-accent" aria-hidden="true" />
              <div>
                <p className="text-sm font-semibold">{t.themeObsidianDark}</p>
                <p className="text-xs text-paper-ink-muted dark:text-obsidian-ink-muted">{t.themeObsidianDarkDesc}</p>
              </div>
            </button>
          </div>
        </div>

        {/* 44-Language Selector */}
        <div className="space-y-3 border-t border-paper-border-soft pt-5 dark:border-obsidian-border-soft">
          <div className="flex items-center gap-1">
            <Globe className="h-4 w-4 text-paper-ink-muted dark:text-obsidian-ink-muted me-1" aria-hidden="true" />
            <label
              htmlFor="settings-language"
              className="text-sm font-semibold text-paper-ink dark:text-obsidian-ink"
            >
              {t.labelLanguage} ({LANGUAGES.length})
            </label>
            <InfoTooltip text={t.tipLanguage} enabled={tooltipsEnabled} ariaLabel={t.tooltipInfoLabel} />
          </div>
          <select
            id="settings-language"
            value={language}
            onChange={(e) => onChangeLanguage(e.target.value)}
            className="w-full min-h-[42px] rounded-lg border border-paper-border-strong bg-paper-subtle px-3 py-2 text-sm text-paper-ink dark:border-obsidian-border-strong dark:bg-obsidian-input dark:text-obsidian-ink"
          >
            {LANGUAGES.map((lang) => (
              <option key={lang.code} value={lang.code}>
                {lang.nativeName} — {lang.name} ({lang.code}){lang.rtl ? ' · RTL' : ''}
              </option>
            ))}
          </select>
        </div>

        {/* Flashing Defaults & Tooltips */}
        <div className="space-y-4 border-t border-paper-border-soft pt-5 dark:border-obsidian-border-soft">
          <h2 className="text-sm font-semibold text-paper-ink dark:text-obsidian-ink">
            {t.settingsDefaultsTitle}
          </h2>
          <div className="grid gap-4 sm:grid-cols-2">
            <label className="space-y-1.5 text-xs font-medium text-paper-ink dark:text-obsidian-ink">
              <span>{t.labelBaudRate}</span>
              <select
                value={defaultBaudRate}
                onChange={(e) => onChangeBaudRate(Number(e.target.value) as BaudRate)}
                className="bidi-ltr w-full min-h-[42px] rounded-lg border border-paper-border-strong bg-paper-subtle px-3 py-2 font-mono text-sm tabular-nums text-paper-ink dark:border-obsidian-border-strong dark:bg-obsidian-input dark:text-obsidian-ink"
              >
                <option value={921600}>921600</option>
                <option value={460800}>460800</option>
                <option value={115200}>115200</option>
              </select>
            </label>
            <div className="flex flex-col justify-end gap-2">
              <label className="flex min-h-[36px] items-center gap-2 text-xs text-paper-ink dark:text-obsidian-ink cursor-pointer">
                <input
                  type="checkbox"
                  checked={tooltipsEnabled}
                  onChange={(e) => onToggleTooltips(e.target.checked)}
                  className="h-4 w-4 rounded accent-paper-accent dark:accent-obsidian-accent"
                />
                <span>{t.labelTooltips}</span>
              </label>
              <label className="flex min-h-[36px] items-center gap-2 text-xs text-paper-ink dark:text-obsidian-ink cursor-pointer">
                <input
                  type="checkbox"
                  checked={defaultVerify}
                  onChange={(e) => onToggleVerify(e.target.checked)}
                  className="h-4 w-4 rounded accent-paper-accent dark:accent-obsidian-accent"
                />
                <span>{t.settingsAlwaysVerify}</span>
              </label>
            </div>
          </div>
        </div>
      </section>
    </div>
  );
}

interface AboutViewProps {
  t: UiStrings;
}

export function AboutView({ t }: AboutViewProps) {
  return (
    <div className="space-y-6 max-w-3xl">
      <section className="rounded-xl border border-paper-border bg-paper-surface p-6 dark:border-obsidian-border dark:bg-obsidian-surface space-y-6">
        <div className="flex flex-col gap-5 sm:flex-row sm:items-center">
          <img
            src={NUFLASH_ICON_URL}
            alt="Nuflash app icon showing a Newfoundland dog holding a lightning bolt"
            referrerPolicy="no-referrer"
            className="h-24 w-24 shrink-0 rounded-2xl border border-paper-border object-cover dark:border-obsidian-border-strong"
          />
          <div className="space-y-1.5">
            <h1 className="text-2xl font-semibold tracking-tight text-paper-ink dark:text-obsidian-ink">
              Nuflash - E-Ink Reader Firmware Flasher
            </h1>
            <p className="text-sm text-paper-ink-secondary dark:text-obsidian-ink-secondary">
              {t.aboutSubtitle} · <span className="bidi-ltr font-mono font-medium">v{APP_VERSION}</span>
            </p>
            <p className="text-xs text-paper-ink-muted dark:text-obsidian-ink-muted">
              MIT · RustedNewfie Desktop Suite
            </p>
          </div>
        </div>

        <div className="rounded-lg border border-paper-accent-border bg-paper-accent-soft p-4 flex gap-3 dark:border-obsidian-accent-border dark:bg-obsidian-accent-soft">
          <ShieldAlert className="mt-0.5 h-5 w-5 shrink-0 text-paper-accent dark:text-obsidian-accent-text" aria-hidden="true" />
          <p className="text-xs leading-relaxed text-paper-accent-body dark:text-obsidian-accent-body">
            <strong>{t.aboutDisclaimerTitle}</strong> {t.aboutDisclaimerBody}
          </p>
        </div>

        <div className="space-y-3 border-t border-paper-border-soft pt-5 dark:border-obsidian-border-soft">
          <h2 className="text-sm font-semibold text-paper-ink dark:text-obsidian-ink">
            {t.aboutCompanions}
          </h2>
          <div className="flex flex-wrap gap-4 text-xs font-medium">
            <a
              href="https://github.com/RustedNewfie/Nuflow"
              target="_blank"
              rel="noreferrer"
              className="text-paper-accent hover:underline dark:text-obsidian-accent"
            >
              Nuflow
            </a>
            <span className="text-paper-border-strong dark:text-obsidian-border-strong" aria-hidden="true">·</span>
            <a
              href="https://github.com/RustedNewfie/Nufolio"
              target="_blank"
              rel="noreferrer"
              className="text-paper-accent hover:underline dark:text-obsidian-accent"
            >
              Nufolio
            </a>
            <span className="text-paper-border-strong dark:text-obsidian-border-strong" aria-hidden="true">·</span>
            <a
              href="https://github.com/RustedNewfie/Nuframe"
              target="_blank"
              rel="noreferrer"
              className="text-paper-accent hover:underline dark:text-obsidian-accent"
            >
              Nuframe
            </a>
          </div>
        </div>

        <div className="space-y-2 border-t border-paper-border-soft pt-5 text-xs text-paper-ink-secondary dark:border-obsidian-border-soft dark:text-obsidian-ink-secondary">
          <p>
            <strong className="text-paper-ink dark:text-obsidian-ink">Typography & Icons:</strong>{' '}
            Plus Jakarta Sans, JetBrains Mono, and Lucide Icons.
          </p>
          <p>
            <strong className="text-paper-ink dark:text-obsidian-ink">Architecture:</strong>{' '}
            Native Rust workspace (<span className="bidi-ltr font-mono">nuflash-core</span>, <span className="bidi-ltr font-mono">nuflash-esp</span>, <span className="bidi-ltr font-mono">nuflash-catalog</span>, <span className="bidi-ltr font-mono">nuflash-i18n</span>, <span className="bidi-ltr font-mono">nuflash-app</span>) paired with this browser-based Web Preview.
          </p>
        </div>
      </section>
    </div>
  );
}
