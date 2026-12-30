import {
  Archive,
  FlaskConical,
  Zap,
  Info,
  Moon,
  Settings,
  Sun,
  Wrench,
  X,
} from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { AboutView, CorpusView, SettingsView, type SettingsValues } from './components/UtilityViews';
import { BackupView } from './components/BackupView';
import { DebugView } from './components/CatalogViews';
import { FlashView } from './components/FlashView';
import { NUFLASH_ICON_URL } from './assets/media';
import { APP_VERSION, DEVICES } from './data/catalog';
import { MAX_BACKUP_RECORDS } from './data/flasherEngine';
import { getStrings, isRtlLanguage, LANGUAGES } from './i18n/languages';
import type { AppSection, BackupRecord, BaudRate, ThemeMode } from './types/nuflash';

const STORAGE_THEME = 'nuflash_theme';
const STORAGE_LANG = 'nuflash_lang';
const STORAGE_BACKUPS = 'nuflash_backups';
const STORAGE_TOOLTIPS = 'nuflash_tooltips';
const STORAGE_BAUD = 'nuflash_default_baud';
const STORAGE_VERIFY = 'nuflash_default_verify';

function safeStorageGet(key: string): string | null {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function safeStorageSet(key: string, value: string): void {
  try {
    window.localStorage.setItem(key, value);
  } catch {
    // Ignore storage quota / sandboxed iframe restrictions cleanly.
  }
}

export default function App() {
  const [section, setSection] = useState<AppSection>('flash');
  const [showSettings, setShowSettings] = useState(false);
  const [showAbout, setShowAbout] = useState(false);
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const dialogCloseRef = useRef<HTMLButtonElement | null>(null);

  const [theme, setTheme] = useState<ThemeMode>(() => {
    const saved = safeStorageGet(STORAGE_THEME);
    return saved === 'obsidian-dark' ? 'obsidian-dark' : 'paper-light';
  });

  const [language, setLanguage] = useState<string>(() => {
    return safeStorageGet(STORAGE_LANG) || 'en';
  });

  const [tooltipsEnabled, setTooltipsEnabled] = useState<boolean>(() => {
    return safeStorageGet(STORAGE_TOOLTIPS) !== 'false';
  });
  const [defaultBaudRate, setDefaultBaudRate] = useState<BaudRate>(() => {
    const saved = Number(safeStorageGet(STORAGE_BAUD));
    return saved === 115200 || saved === 460800 || saved === 921600 ? saved : 921600;
  });
  const [defaultVerify, setDefaultVerify] = useState<boolean>(() => {
    return safeStorageGet(STORAGE_VERIFY) !== 'false';
  });
  const [serialPort, setSerialPort] = useState<string>('/dev/ttyACM0');
  const [selectedDeviceId, setSelectedDeviceId] = useState<string>(DEVICES[0].id);

  const [backups, setBackups] = useState<BackupRecord[]>(() => {
    try {
      const raw = safeStorageGet(STORAGE_BACKUPS);
      const parsed = raw ? (JSON.parse(raw) as BackupRecord[]) : [];
      return Array.isArray(parsed) ? parsed.slice(0, MAX_BACKUP_RECORDS) : [];
    } catch {
      return [];
    }
  });

  const t = useMemo(() => getStrings(language), [language]);
  const rtl = useMemo(() => isRtlLanguage(language), [language]);

  useEffect(() => {
    const root = document.documentElement;
    if (theme === 'obsidian-dark') {
      root.classList.add('dark');
    } else {
      root.classList.remove('dark');
    }
  }, [theme]);

  useEffect(() => {
    document.documentElement.lang = language;
    document.documentElement.dir = rtl ? 'rtl' : 'ltr';
  }, [language, rtl]);

  useEffect(() => {
    safeStorageSet(STORAGE_BACKUPS, JSON.stringify(backups.slice(0, MAX_BACKUP_RECORDS)));
  }, [backups]);

  function applySettings(next: SettingsValues, persist: boolean) {
    setTheme(next.theme);
    setLanguage(next.language);
    setTooltipsEnabled(next.tooltipsEnabled);
    setDefaultBaudRate(next.defaultBaudRate);
    setDefaultVerify(next.defaultVerify);
    if (persist) {
      safeStorageSet(STORAGE_THEME, next.theme);
      safeStorageSet(STORAGE_LANG, next.language);
      safeStorageSet(STORAGE_TOOLTIPS, String(next.tooltipsEnabled));
      safeStorageSet(STORAGE_BAUD, String(next.defaultBaudRate));
      safeStorageSet(STORAGE_VERIFY, String(next.defaultVerify));
    }
  }

  const dialogOpen = showSettings || showAbout;
  function closeDialog() {
    setShowSettings(false);
    setShowAbout(false);
  }

  // Focus trap, scroll lock and Escape dismissal for Settings/About dialogs.
  useEffect(() => {
    if (!dialogOpen) return;
    const prevOverflow = document.body.style.overflow;
    document.body.style.overflow = 'hidden';
    dialogCloseRef.current?.focus();
    function onKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') {
        setShowSettings(false);
        setShowAbout(false);
        return;
      }
      if (e.key === 'Tab' && dialogRef.current) {
        const focusables = dialogRef.current.querySelectorAll<HTMLElement>(
          'button:not([disabled]), select:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])',
        );
        if (focusables.length === 0) return;
        const first = focusables[0];
        const last = focusables[focusables.length - 1];
        if (e.shiftKey && document.activeElement === first) {
          e.preventDefault();
          last.focus();
        } else if (!e.shiftKey && document.activeElement === last) {
          e.preventDefault();
          first.focus();
        }
      }
    }
    window.addEventListener('keydown', onKeyDown);
    return () => {
      document.body.style.overflow = prevOverflow;
      window.removeEventListener('keydown', onKeyDown);
    };
  }, [dialogOpen]);

  const navItems: Array<{ id: AppSection; label: string; icon: typeof Zap }> = [
    { id: 'flash', label: t.navFlash, icon: Zap },
    { id: 'backup', label: t.navBackup, icon: Archive },
    { id: 'debug', label: t.navDebug, icon: Wrench },
    { id: 'corpus', label: t.navCorpus, icon: FlaskConical },
  ];


  function handleSelectSection(id: AppSection) {
    setSection(id);
  }

  return (
    <div className="min-h-screen bg-paper-canvas text-paper-ink dark:bg-obsidian-canvas dark:text-obsidian-ink flex flex-col">
      <a
        href="#main-content"
        className="sr-only focus:not-sr-only focus:fixed focus:start-4 focus:top-4 focus:z-[60] focus:bg-black focus:px-4 focus:py-2 focus:text-sm focus:font-semibold focus:text-white dark:focus:bg-white dark:focus:text-black"
      >
        {t.skipToContent}
      </a>
      {/* Sibling top header: icon + name + version, main tabs, Settings/About top-right. */}
      <header className="sticky top-0 z-30 border-b border-paper-border bg-paper-canvas px-4 py-2 dark:border-obsidian-border-soft dark:bg-obsidian-canvas sm:px-6 lg:px-8">
        <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
          <img src={NUFLASH_ICON_URL} alt="Nuflash" referrerPolicy="no-referrer" className="h-7 w-7 border border-paper-border object-cover dark:border-obsidian-border-strong" />
          <span className="text-lg font-bold tracking-tight">Nuflash</span>
          <span className="text-paper-border-strong dark:text-obsidian-border-strong" aria-hidden="true">|</span>
          <span className="bidi-ltr text-xs text-paper-ink-muted dark:text-obsidian-ink-muted">v{APP_VERSION}</span>
          <nav aria-label={t.navPrimaryAria} className="flex flex-wrap items-center gap-1.5">
            {navItems.map((item) => {
              const Icon = item.icon;
              const active = section === item.id;
              return (
                <button key={item.id} type="button" aria-current={active ? 'page' : undefined} onClick={() => handleSelectSection(item.id)}
                  className={`inline-flex min-h-[36px] items-center gap-2 border px-3 py-1.5 text-sm font-medium whitespace-nowrap transition-colors duration-150 ${active ? 'border-black bg-black text-white dark:border-white dark:bg-white dark:text-black' : 'border-paper-border-strong bg-paper-surface hover:bg-paper-hover dark:border-obsidian-border-strong dark:bg-obsidian-surface dark:hover:bg-obsidian-hover'}`}>
                  <Icon className="h-4 w-4 shrink-0" aria-hidden="true" />
                  <span>{item.label}</span>
                </button>
              );
            })}
          </nav>
          <div className="ms-auto flex items-center gap-2">
            <label className="sr-only" htmlFor="quick-language">{t.labelLanguage}</label>
            <select id="quick-language" value={language} onChange={(e) => { setLanguage(e.target.value); safeStorageSet(STORAGE_LANG, e.target.value); }} className="hidden sm:block min-h-[36px] border border-paper-border-strong bg-paper-surface px-2.5 py-1.5 text-xs dark:border-obsidian-border-strong dark:bg-obsidian-surface">
              {LANGUAGES.map((lang) => (<option key={lang.code} value={lang.code}>{lang.flag} {lang.nativeName}</option>))}
            </select>
            <button type="button" aria-label={theme === 'paper-light' ? t.themeObsidianDark : t.themePaperLight} aria-pressed={theme === 'obsidian-dark'} title={theme === 'paper-light' ? t.themeObsidianDark : t.themePaperLight} onClick={() => setTheme((prev) => { const next = prev === 'paper-light' ? 'obsidian-dark' : 'paper-light'; safeStorageSet(STORAGE_THEME, next); return next; })} className="inline-flex h-9 w-9 items-center justify-center border border-paper-border-strong bg-paper-surface hover:bg-paper-hover dark:border-obsidian-border-strong dark:bg-obsidian-surface dark:hover:bg-obsidian-hover">
              {theme === 'paper-light' ? <Moon className="h-4 w-4" aria-hidden="true" /> : <Sun className="h-4 w-4" aria-hidden="true" />}
            </button>
            <button type="button" onClick={() => setShowSettings(true)} className="inline-flex min-h-[36px] items-center gap-2 border border-paper-border-strong bg-paper-surface px-3 py-1.5 text-sm font-medium hover:bg-paper-hover dark:border-obsidian-border-strong dark:bg-obsidian-surface dark:hover:bg-obsidian-hover">
              <Settings className="h-4 w-4" aria-hidden="true" />{t.navSettings}
            </button>
            <button type="button" onClick={() => setShowAbout(true)} className="inline-flex min-h-[36px] items-center gap-2 border border-paper-border-strong bg-paper-surface px-3 py-1.5 text-sm font-medium hover:bg-paper-hover dark:border-obsidian-border-strong dark:bg-obsidian-surface dark:hover:bg-obsidian-hover">
              <Info className="h-4 w-4" aria-hidden="true" />{t.navAbout}
            </button>
          </div>
        </div>
      </header>

      <main id="main-content" tabIndex={-1} className="mx-auto w-full max-w-6xl flex-1 px-4 py-6 sm:px-6 lg:px-8 focus:outline-none">
        <div key={section} className="nf-view-enter">
          {section === 'flash' && (
            <FlashView t={t} language={language} tooltipsEnabled={tooltipsEnabled} defaultBaudRate={defaultBaudRate} defaultVerify={defaultVerify} serialPort={serialPort} onChangeSerialPort={setSerialPort} selectedDeviceId={selectedDeviceId} onSelectDevice={setSelectedDeviceId} onOpenBackup={() => setSection('backup')} />
          )}
          {section === 'backup' && (
            <BackupView t={t} language={language} tooltipsEnabled={tooltipsEnabled} defaultBaudRate={defaultBaudRate} serialPort={serialPort} onChangeSerialPort={setSerialPort} selectedDeviceId={selectedDeviceId} onSelectDevice={setSelectedDeviceId} backups={backups} onAddBackup={(record) => setBackups((prev) => [record, ...prev].slice(0, MAX_BACKUP_RECORDS))} onDeleteBackup={(id) => setBackups((prev) => prev.filter((item) => item.id !== id))} onClearBackups={() => setBackups([])} />
          )}
          {section === 'debug' && <DebugView t={t} />}
          {section === 'corpus' && <CorpusView t={t} />}
        </div>
      </main>

      <footer className="border-t border-paper-border px-4 py-2 text-xs text-paper-ink-muted dark:border-obsidian-border-soft dark:text-obsidian-ink-muted sm:px-6 lg:px-8">
        {t.footerPreviewLabel}
      </footer>

      {dialogOpen && (
        <div ref={dialogRef} role="dialog" aria-modal="true" aria-label={showSettings ? t.navSettings : 'About Nuflash - E-Ink Reader Firmware Flasher'} className="fixed inset-0 z-50 flex items-center justify-center p-4">
          <div className="fixed inset-0 bg-black/50" aria-hidden="true" onClick={closeDialog} />
          <div className={`relative z-10 max-h-[90vh] w-full overflow-y-auto border border-paper-border-strong bg-paper-canvas p-5 dark:border-obsidian-border-strong dark:bg-obsidian-canvas ${showSettings ? 'max-w-2xl' : 'max-w-xl'}`}>
            <div className="mb-4 flex items-center justify-between border-b border-paper-border pb-3 dark:border-obsidian-border-strong">
              <h2 className="text-lg font-normal text-paper-ink dark:text-obsidian-ink">{showSettings ? t.navSettings : 'About Nuflash - E-Ink Reader Firmware Flasher'}</h2>
              <button ref={dialogCloseRef} type="button" aria-label={t.navCloseMenu} onClick={closeDialog} className="inline-flex h-9 w-9 items-center justify-center border border-paper-border-strong bg-paper-surface hover:bg-paper-hover dark:border-obsidian-border-strong dark:bg-obsidian-surface dark:hover:bg-obsidian-hover">
                <X className="h-4 w-4" aria-hidden="true" />
              </button>
            </div>
            {showSettings && (
              <SettingsView
                t={t}
                values={{ theme, language, tooltipsEnabled, defaultBaudRate, defaultVerify }}
                onApply={(next) => applySettings(next, false)}
                onSaveDefault={(next) => applySettings(next, true)}
                onClose={closeDialog}
              />
            )}
            {showAbout && <AboutView t={t} onClose={closeDialog} />}
          </div>
        </div>
      )}
    </div>
  );
}
