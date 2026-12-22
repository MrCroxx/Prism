import { useState } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { api, ApiError } from "@/api/client";
import { LanguageSwitcher } from "@/components/LanguageSwitcher";
import { PrismLogo } from "@/components/PrismLogo";
import { useI18n } from "@/i18n";

export function AuthPage({
  needsSetup,
  onSuccess,
  onCancel,
}: {
  needsSetup: boolean;
  onSuccess?: () => void;
  onCancel?: () => void;
}) {
  const { t } = useI18n();
  const queryClient = useQueryClient();
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);

  const mutation = useMutation({
    mutationFn: () =>
      needsSetup ? api.setupAdmin(username, password) : api.login(username, password),
    onSuccess: async () => {
      setError(null);
      await queryClient.invalidateQueries({ queryKey: ["auth-status"] });
      await queryClient.invalidateQueries({ queryKey: ["me"] });
      onSuccess?.();
    },
    onError: (err) => {
      setError(err instanceof ApiError ? err.message : t("auth.failed"));
    },
  });

  return (
    <div className="relative flex min-h-screen items-center justify-center bg-zinc-950 px-4">
      <div className="absolute right-4 top-4">
        <LanguageSwitcher />
      </div>
      <div className="w-full max-w-sm rounded-2xl border border-zinc-800 bg-zinc-900/70 p-7 shadow-2xl backdrop-blur">
        <div className="mb-6 flex items-center gap-3">
          <div className="flex h-10 w-10 items-center justify-center rounded-xl bg-zinc-950 ring-1 ring-white/10">
            <PrismLogo className="h-6 w-6" />
          </div>
          <div>
            <h1 className="text-lg font-semibold text-white">Prism</h1>
            {needsSetup && <p className="text-xs text-zinc-400">{t("auth.setup")}</p>}
          </div>
        </div>

        <form
          onSubmit={(e) => {
            e.preventDefault();
            mutation.mutate();
          }}
          className="space-y-4"
        >
          <div>
            <label className="mb-1.5 block text-xs font-medium text-zinc-300">
              {t("auth.username")}
            </label>
            <input
              type="text"
              required
              autoComplete="username"
              value={username}
              onChange={(e) => setUsername(e.target.value)}
              placeholder={needsSetup ? "admin" : t("auth.username")}
              className="w-full rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-sm text-white outline-none focus:border-indigo-500"
            />
          </div>

          <div>
            <label className="mb-1.5 block text-xs font-medium text-zinc-300">
              {t("auth.password")}
            </label>
            <input
              type="password"
              required
              minLength={6}
              autoComplete={needsSetup ? "new-password" : "current-password"}
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              placeholder={t("auth.password")}
              className="w-full rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-sm text-white outline-none focus:border-indigo-500"
            />
          </div>

          {error && (
            <div className="rounded-lg border border-red-500/40 bg-red-500/10 px-3 py-2 text-xs text-red-300">
              {error}
            </div>
          )}

          <button
            type="submit"
            disabled={mutation.isPending}
            className="w-full rounded-lg bg-indigo-500 px-4 py-2.5 text-sm font-medium text-white transition hover:bg-indigo-400 disabled:opacity-50"
          >
            {mutation.isPending ? "..." : needsSetup ? t("auth.setup") : t("auth.signIn")}
          </button>
          {onCancel && (
            <button
              type="button"
              onClick={onCancel}
              className="w-full rounded-lg border border-zinc-800 px-4 py-2 text-xs text-zinc-400 hover:text-white"
            >
              {t("common.cancel")}
            </button>
          )}
        </form>
      </div>
    </div>
  );
}
