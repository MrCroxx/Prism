import { useEffect, useRef, useState } from "react";
import { Check, Globe } from "lucide-react";
import { useI18n, type Locale } from "@/i18n";

const OPTIONS: { value: Locale; label: string; short: string }[] = [
  { value: "en", label: "English", short: "EN" },
  { value: "zh", label: "简体中文", short: "中" },
];

export function LanguageSwitcher() {
  const { locale, setLocale, t } = useI18n();
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (e: PointerEvent) => {
      if (rootRef.current && !rootRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    window.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [open]);

  return (
    <div ref={rootRef} className="relative">
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        className={`flex h-8 w-8 items-center justify-center rounded-lg border transition ${
          open
            ? "border-indigo-500/60 bg-indigo-500/15 text-indigo-200"
            : "border-zinc-700/80 bg-zinc-950/55 text-zinc-300 hover:border-zinc-600 hover:bg-zinc-800/80 hover:text-white"
        }`}
        title={t("nav.language")}
        aria-label={t("nav.language")}
        aria-expanded={open}
        aria-haspopup="menu"
      >
        <Globe className="h-3.5 w-3.5" />
      </button>

      {open && (
        <div
          role="menu"
          className="absolute right-0 top-10 z-50 w-36 overflow-hidden rounded-xl border border-zinc-700/85 bg-zinc-900/98 p-1 shadow-2xl shadow-black/80 ring-1 ring-white/10 backdrop-blur-xl"
        >
          {OPTIONS.map((opt) => {
            const active = locale === opt.value;
            return (
              <button
                key={opt.value}
                type="button"
                role="menuitemradio"
                aria-checked={active}
                onClick={() => {
                  setLocale(opt.value);
                  setOpen(false);
                }}
                className={`flex w-full items-center justify-between gap-2 rounded-lg px-2.5 py-2 text-left text-xs transition ${
                  active
                    ? "bg-indigo-500/20 font-medium text-white"
                    : "text-zinc-300 hover:bg-zinc-800/90 hover:text-white"
                }`}
              >
                <span>{opt.label}</span>
                {active && <Check className="h-3.5 w-3.5 text-indigo-300" />}
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}
