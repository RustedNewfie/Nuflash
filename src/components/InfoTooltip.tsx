import { HelpCircle } from 'lucide-react';
import { useEffect, useId, useRef, useState } from 'react';

interface InfoTooltipProps {
  text: string;
  enabled: boolean;
  ariaLabel?: string;
}

// Module-level timestamp so adjacent tooltips open immediately after one closes.
let lastTooltipClosedAt = 0;
const HOVER_INTENT_DELAY_MS = 300;
const WARM_HANDOFF_WINDOW_MS = 450;

export function InfoTooltip({
  text,
  enabled,
  ariaLabel = 'More information',
}: InfoTooltipProps) {
  const [open, setOpen] = useState(false);
  const [alignClass, setAlignClass] = useState<'center' | 'start' | 'end'>('center');
  const [openBelow, setOpenBelow] = useState(false);
  const containerRef = useRef<HTMLSpanElement | null>(null);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const timerRef = useRef<number | null>(null);
  const tooltipId = useId();

  useEffect(() => {
    return () => {
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
      }
    };
  }, []);

  useEffect(() => {
    if (!open || !triggerRef.current) return;
    const rect = triggerRef.current.getBoundingClientRect();
    const halfWidth = 136; // w-64 (256px) + small margin
    const isRtl = document.documentElement.dir === 'rtl';

    if (rect.left + rect.width / 2 < halfWidth) {
      setAlignClass(isRtl ? 'end' : 'start');
    } else if (window.innerWidth - (rect.left + rect.width / 2) < halfWidth) {
      setAlignClass(isRtl ? 'start' : 'end');
    } else {
      setAlignClass('center');
    }

    setOpenBelow(rect.top < 110);

    function onPointerDown(e: PointerEvent) {
      if (containerRef.current && !containerRef.current.contains(e.target as Node)) {
        clearPendingTimer();
        setOpen((prev) => {
          if (prev) lastTooltipClosedAt = Date.now();
          return false;
        });
      }
    }
    document.addEventListener('pointerdown', onPointerDown);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
    };
  }, [open]);

  if (!enabled) {
    return null;
  }

  function clearPendingTimer() {
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  }

  function scheduleOpen() {
    clearPendingTimer();
    const warm = Date.now() - lastTooltipClosedAt < WARM_HANDOFF_WINDOW_MS;
    if (warm) {
      setOpen(true);
      return;
    }
    timerRef.current = window.setTimeout(() => {
      setOpen(true);
      timerRef.current = null;
    }, HOVER_INTENT_DELAY_MS);
  }

  function closeNow() {
    clearPendingTimer();
    setOpen((prev) => {
      if (prev) {
        lastTooltipClosedAt = Date.now();
      }
      return false;
    });
  }

  const horizontalClass =
    alignClass === 'start'
      ? 'start-0'
      : alignClass === 'end'
        ? 'end-0'
        : 'left-1/2 -translate-x-1/2';

  const verticalClass = openBelow ? 'top-full mt-2' : 'bottom-full mb-2';

  return (
    <span
      ref={containerRef}
      className="relative inline-flex items-center shrink-0"
      onMouseEnter={scheduleOpen}
      onMouseLeave={closeNow}
    >
      <button
        ref={triggerRef}
        type="button"
        aria-label={ariaLabel}
        aria-describedby={open ? tooltipId : undefined}
        onFocus={() => {
          clearPendingTimer();
          setOpen(true);
        }}
        onBlur={closeNow}
        onClick={(e) => {
          e.stopPropagation();
          clearPendingTimer();
          setOpen((prev) => !prev);
        }}
        onKeyDown={(e) => {
          if (e.key === 'Escape') {
            closeNow();
            triggerRef.current?.blur();
          }
        }}
        className="inline-flex h-9 w-9 sm:h-7 sm:w-7 items-center justify-center rounded-full text-paper-ink-muted hover:text-paper-accent dark:text-obsidian-ink-muted dark:hover:text-obsidian-accent transition-colors duration-150 cursor-help"
      >
        <HelpCircle className="h-3.5 w-3.5" aria-hidden="true" />
      </button>
      {open && (
        <span
          id={tooltipId}
          role="tooltip"
          className={`nf-tooltip-enter pointer-events-none absolute z-40 w-64 max-w-[calc(100vw-2rem)] ${verticalClass} ${horizontalClass} rounded-lg border border-paper-border-strong bg-paper-ink px-3 py-2 text-xs leading-relaxed font-normal text-paper-canvas shadow-lg dark:border-obsidian-border-strong dark:bg-obsidian-ink dark:text-obsidian-canvas`}
        >
          {text}
        </span>
      )}
    </span>
  );
}
