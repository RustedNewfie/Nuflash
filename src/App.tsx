import {
  Archive,
  Cpu,
  FlaskConical,
  HardDriveUpload,
  Info,
  Layers,
  Menu,
  Moon,
  Settings,
  Sun,
  Wrench,
  X,
} from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { AboutView, CorpusView, SettingsView } from './components/UtilityViews';
import { BackupView } from './components/BackupView';
import { DebugView, DevicesView, FirmwaresView } from './components/CatalogViews';
import { FlashView } from './components/FlashView';
import { NUFLASH_ICON_URL } from './assets/media';
import { APP_VERSION, DEVICES, FIRMWARES } from './data/catalog';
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
  const [mobileMenuOpen, setMobileMenuOpen] = useState(false);
  const drawerRef = useRef<HTMLDivElement | null>(null);
  const drawerCloseRef = useRef<HTMLButtonElement | null>(null);
  const menuTriggerRef = useRef<HTMLButtonElement | null>(null);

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
  const [selectedFirmwareId, setSelectedFirmwareId] = useState<string>(FIRMWARES[0].id);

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
    safeStorageSet(STORAGE_THEME, theme);
  }, [theme]);

  useEffect(() => {
    document.documentElement.lang = language;
    document.documentElement.dir = rtl ? 'rtl' : 'ltr';
    safeStorageSet(STORAGE_LANG, language);
  }, [language, rtl]);

  useEffect(() => {
    safeStorageSet(STORAGE_BACKUPS, JSON.stringify(backups.slice(0, MAX_BACKUP_RECORDS)));
  }, [backups]);

  useEffect(() => {
    safeStorageSet(STORAGE_TOOLTIPS, String(tooltipsEnabled));
  }, [tooltipsEnabled]);

  useEffect(() => {
    safeStorageSet(STORAGE_BAUD, String(defaultBaudRate));
  }, [defaultBaudRate]);

  useEffect(() => {
    safeStorageSet(STORAGE_VERIFY, String(defaultVerify));
  }, [defaultVerify]);

  function closeMobileDrawer() {
    setMobileMenuOpen(false);
    menuTriggerRef.current?.focus();
  }

  // Focus trap, scroll lock, Escape dismissal & focus handoff for the mobile navigation drawer.
  useEffect(() => {
    if (!mobileMenuOpen) return;
    const prevOverflow = document.body.style.overflow;
    document.body.style.overflow = 'hidden';
    drawerCloseRef.current?.focus();

    function onKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') {
        setMobileMenuOpen(false);
        menuTriggerRef.current?.focus();
        return;
      }
      if (e.key === 'Tab' && drawerRef.current) {
        const focusables = drawerRef.current.querySelectorAll<HTMLElement>(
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
  }, [mobileMenuOpen]);

  const navItems: Array<{ id: AppSection; label: string; icon: typeof HardDriveUpload }> = [
    { id: 'flash', label: t.navFlash, icon: HardDriveUpload },
    { id: 'backup', label: t.navBackup, icon: Archive },
    { id: 'devices', label: t.navDevices, icon: Cpu },
    { id: 'firmwares', label: t.navFirmwares, icon: Layers },
    { id: 'debug', label: t.navDebug, icon: Wrench },
    { id: 'corpus', label: t.navCorpus, icon: FlaskConical },
    { id: 'settings', label: t.navSettings, icon: Settings },
    { id: 'about', label: t.navAbout, icon: Info },
  ];

  const activeNav = navItems.find((item) => item.id === section) ?? navItems[0];

  function handleSelectSection(id: AppSection) {
    setSection(id);
    setMobileMenuOpen(false);
  }

  return (
    <div className="min-h-screen bg-paper-canvas text-paper-ink dark:bg-obsidian-canvas dark:text-obsidian-ink flex">
      <a
        href="#main-content"
        className="sr-only focus:not-sr-only focus:fixed focus:start-4 focus:top-4 focus:z-[60] focus:rounded-lg focus:bg-paper-accent focus:px-4 focus:py-2 focus:text-sm focus:font-semibold focus:text-white dark:focus:bg-obsidian-accent dark:focus:text-obsidian-accent-ink"
      >
        {t.skipToContent}
      </a>
      {/* Desktop Sidebar */}
      <aside className="hidden lg:flex w-64 shrink-0 flex-col border-e border-paper-border bg-paper-sidebar dark:border-obsidian-border-soft dark:bg-obsidian-sidebar">
        <div className="flex items-center gap-3 px-5 py-5 border-b border-paper-border-soft dark:border-obsidian-border-soft">
          <img
            src={NUFLASH_ICON_URL}
            alt="Nuflash"
            referrerPolicy="no-referrer"
            className="h-10 w-10 rounded-xl border border-paper-border object-cover dark:border-obsidian-border-strong"
          />
          <div className="min-w-0">
            <p className="text-base font-bold tracking-tight text-paper-ink dark:text-obsidian-ink truncate">
              Nuflash
            </p>
            <p className="bidi-ltr text-start text-xs text-paper-ink-muted dark:text-obsidian-ink-muted font-mono">
              v{APP_VERSION}
            </p>
          </div>
        </div>

        <nav aria-label={t.navPrimaryAria} className="flex-1 p-3 space-y-1">
          {navItems.map((item) => {
            const Icon = item.icon;
            const active = section === item.id;
            return (
              <button
                key={item.id}
                type="button"
                aria-current={active ? 'page' : undefined}
                onClick={() => handleSelectSection(item.id)}
                className={`flex w-full items-center gap-2.5 rounded-lg px-3 py-2.5 min-h-[40px] text-sm font-medium whitespace-nowrap transition-colors duration-150 ${
                  active
                    ? 'bg-paper-selected text-paper-ink dark:bg-obsidian-selected dark:text-obsidian-ink'
                    : 'text-paper-ink-secondary hover:bg-paper-hover hover:text-paper-ink dark:text-obsidian-ink-secondary dark:hover:bg-obsidian-hover dark:hover:text-obsidian-ink'
                }`}
              >
                <Icon
                  className={`h-4 w-4 shrink-0 ${
                    active ? 'text-paper-accent dark:text-obsidian-accent' : ''
                  }`}
                  aria-hidden="true"
                />
                <span className="truncate">{item.label}</span>
              </button>
            );
          })}
        </nav>

        <div className="border-t border-paper-border-soft px-5 py-4 text-xs text-paper-ink-muted dark:border-obsidian-border-soft dark:text-obsidian-ink-muted">
          {t.footerPreviewLabel}
        </div>
      </aside>

      {/* Mobile Drawer */}
      {mobileMenuOpen && (
        <div
          ref={drawerRef}
          id="mobile-nav-drawer"
          role="dialog"
          aria-modal="true"
          aria-label={t.navMobileAria}
          className="fixed inset-0 z-50 lg:hidden flex"
        >
          <div
            className="nf-backdrop-enter fixed inset-0 bg-black/50"
            aria-hidden="true"
            onClick={closeMobileDrawer}
          />
          <aside className="nf-drawer-enter relative z-10 flex w-72 max-w-[82vw] flex-col bg-paper-sidebar dark:bg-obsidian-sidebar border-e border-paper-border dark:border-obsidian-border-soft">
            <div className="flex items-center justify-between px-5 py-4 border-b border-paper-border-soft dark:border-obsidian-border-soft">
              <div className="flex items-center gap-2.5">
                <img
                  src={NUFLASH_ICON_URL}
                  alt="Nuflash"
                  referrerPolicy="no-referrer"
                  className="h-8 w-8 rounded-lg object-cover"
                />
                <span className="font-bold text-paper-ink dark:text-obsidian-ink">Nuflash</span>
              </div>
              <button
                ref={drawerCloseRef}
                type="button"
                aria-label={t.navCloseMenu}
                onClick={closeMobileDrawer}
                className="inline-flex h-10 w-10 items-center justify-center rounded-lg text-paper-ink-secondary hover:bg-paper-hover dark:text-obsidian-ink-secondary dark:hover:bg-obsidian-selected transition-colors duration-150"
              >
                <X className="h-5 w-5" aria-hidden="true" />
              </button>
            </div>
            <nav aria-label={t.navMobileAria} className="flex-1 p-3 space-y-1">
              {navItems.map((item) => {
                const Icon = item.icon;
                const active = section === item.id;
                return (
                  <button
                    key={item.id}
                    type="button"
                    aria-current={active ? 'page' : undefined}
                    onClick={() => handleSelectSection(item.id)}
                    className={`flex w-full items-center gap-2.5 rounded-lg px-3 py-2.5 min-h-[44px] text-sm font-medium transition-colors duration-150 ${
                      active
                        ? 'bg-paper-selected text-paper-ink dark:bg-obsidian-selected dark:text-obsidian-ink'
                        : 'text-paper-ink-secondary hover:bg-paper-hover dark:text-obsidian-ink-secondary dark:hover:bg-obsidian-hover'
                    }`}
                  >
                    <Icon
                      className={`h-4 w-4 shrink-0 ${
                        active ? 'text-paper-accent dark:text-obsidian-accent' : ''
                      }`}
                      aria-hidden="true"
                    />
                    <span>{item.label}</span>
                  </button>
                );
              })}
            </nav>
            <div className="border-t border-paper-border-soft p-4 dark:border-obsidian-border-soft">
              <label htmlFor="mobile-language" className="mb-1.5 block text-xs font-medium text-paper-ink-secondary dark:text-obsidian-ink-secondary">
                {t.labelLanguage}
              </label>
              <select
                id="mobile-language"
                value={language}
                onChange={(e) => setLanguage(e.target.value)}
                className="w-full min-h-[40px] rounded-lg border border-paper-border-strong bg-paper-surface px-2.5 py-1.5 text-xs text-paper-ink dark:border-obsidian-border-strong dark:bg-obsidian-surface dark:text-obsidian-ink"
              >
                {LANGUAGES.map((lang) => (
                  <option key={lang.code} value={lang.code}>
                    {lang.nativeName}
                  </option>
                ))}
              </select>
            </div>
          </aside>
        </div>
      )}

      {/* Main Column */}
      <div className="flex-1 min-w-0 flex flex-col">
        <header className="sticky top-0 z-30 flex items-center justify-between gap-4 border-b border-paper-border bg-paper-canvas px-4 py-2.5 dark:border-obsidian-border-soft dark:bg-obsidian-canvas sm:px-6 lg:px-8">
          <div className="flex items-center gap-2.5 min-w-0">
            <button
              ref={menuTriggerRef}
              type="button"
              aria-label={t.navOpenMenu}
              aria-expanded={mobileMenuOpen}
              aria-controls="mobile-nav-drawer"
              onClick={() => setMobileMenuOpen(true)}
              className="inline-flex h-10 w-10 items-center justify-center rounded-lg text-paper-ink hover:bg-paper-selected lg:hidden dark:text-obsidian-ink dark:hover:bg-obsidian-hover transition-colors duration-150"
            >
              <Menu className="h-5 w-5" aria-hidden="true" />
            </button>
            <div className="flex items-center gap-2 text-sm min-w-0">
              <span className="font-semibold text-paper-ink dark:text-obsidian-ink whitespace-nowrap">
                Nuflash
              </span>
              <span className="text-paper-border-strong dark:text-obsidian-border-strong" aria-hidden="true">/</span>
              <span className="text-paper-ink-secondary dark:text-obsidian-ink-secondary truncate">
                {activeNav.label}
              </span>
            </div>
          </div>

          <div className="flex items-center gap-2 shrink-0">
            <label className="sr-only" htmlFor="quick-language">
              {t.labelLanguage}
            </label>
            <select
              id="quick-language"
              value={language}
              onChange={(e) => setLanguage(e.target.value)}
              className="hidden sm:block min-h-[36px] rounded-lg border border-paper-border-strong bg-paper-surface px-2.5 py-1.5 text-xs text-paper-ink dark:border-obsidian-border-strong dark:bg-obsidian-surface dark:text-obsidian-ink"
            >
              {LANGUAGES.map((lang) => (
                <option key={lang.code} value={lang.code}>
                  {lang.nativeName}
                </option>
              ))}
            </select>
            <button
              type="button"
              aria-label={theme === 'paper-light' ? t.themeObsidianDark : t.themePaperLight}
              aria-pressed={theme === 'obsidian-dark'}
              title={theme === 'paper-light' ? t.themeObsidianDark : t.themePaperLight}
              onClick={() =>
                setTheme((prev) => (prev === 'paper-light' ? 'obsidian-dark' : 'paper-light'))
              }
              className="inline-flex h-10 w-10 sm:h-9 sm:w-9 items-center justify-center rounded-lg border border-paper-border-strong bg-paper-surface text-paper-ink hover:bg-paper-hover transition-colors duration-150 dark:border-obsidian-border-strong dark:bg-obsidian-surface dark:text-obsidian-ink dark:hover:bg-obsidian-hover"
            >
              {theme === 'paper-light' ? (
                <Moon className="h-4 w-4" aria-hidden="true" />
              ) : (
                <Sun className="h-4 w-4" aria-hidden="true" />
              )}
            </button>
          </div>
        </header>

        <main id="main-content" tabIndex={-1} className="mx-auto w-full max-w-6xl flex-1 px-4 py-6 sm:px-6 lg:px-8 focus:outline-none">
          <div key={section} className="nf-view-enter">
            {section === 'flash' && (
              <FlashView
                t={t}
                language={language}
                tooltipsEnabled={tooltipsEnabled}
                defaultBaudRate={defaultBaudRate}
                defaultVerify={defaultVerify}
                serialPort={serialPort}
                onChangeSerialPort={setSerialPort}
                selectedDeviceId={selectedDeviceId}
                onSelectDevice={setSelectedDeviceId}
                selectedFirmwareId={selectedFirmwareId}
                onSelectFirmware={setSelectedFirmwareId}
                onOpenBackup={() => setSection('backup')}
              />
            )}
            {section === 'backup' && (
              <BackupView
                t={t}
                language={language}
                tooltipsEnabled={tooltipsEnabled}
                defaultBaudRate={defaultBaudRate}
                serialPort={serialPort}
                onChangeSerialPort={setSerialPort}
                selectedDeviceId={selectedDeviceId}
                onSelectDevice={setSelectedDeviceId}
                backups={backups}
                onAddBackup={(record) =>
                  setBackups((prev) => [record, ...prev].slice(0, MAX_BACKUP_RECORDS))
                }
                onDeleteBackup={(id) =>
                  setBackups((prev) => prev.filter((item) => item.id !== id))
                }
                onClearBackups={() => setBackups([])}
              />
            )}
            {section === 'devices' && (
              <DevicesView
                t={t}
                onSelectForFlash={(id) => {
                  setSelectedDeviceId(id);
                  setSection('flash');
                }}
              />
            )}
            {section === 'firmwares' && (
              <FirmwaresView
                t={t}
                onSelectForFlash={(fwId) => {
                  setSelectedFirmwareId(fwId);
                  setSection('flash');
                }}
              />
            )}
            {section === 'debug' && <DebugView t={t} />}
            {section === 'corpus' && <CorpusView t={t} />}
            {section === 'settings' && (
              <SettingsView
                t={t}
                theme={theme}
                onChangeTheme={setTheme}
                language={language}
                onChangeLanguage={setLanguage}
                tooltipsEnabled={tooltipsEnabled}
                onToggleTooltips={setTooltipsEnabled}
                defaultBaudRate={defaultBaudRate}
                onChangeBaudRate={setDefaultBaudRate}
                defaultVerify={defaultVerify}
                onToggleVerify={setDefaultVerify}
              />
            )}
            {section === 'about' && <AboutView t={t} />}
          </div>
        </main>
      </div>
    </div>
  );
}
