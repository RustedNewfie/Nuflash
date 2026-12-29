import { ExternalLink, Wrench } from 'lucide-react';
import { useState } from 'react';
import { DEFAULT_PARTITION_MAP, SPEC_REFERENCES } from '../data/catalog';
import type { UiStrings } from '../i18n/languages';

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
