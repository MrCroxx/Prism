import { Loader2 } from "lucide-react";
import type { JobRecord } from "@/api/types";

export function JobRow({ job }: { job: JobRecord }) {
  const pct =
    job.progress_total > 0
      ? Math.min(100, Math.round((job.progress_current / job.progress_total) * 100))
      : job.status === "completed"
        ? 100
        : 0;

  return (
    <div className="space-y-1.5 px-4 py-3 text-xs">
      <div className="flex items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-2">
          {job.status === "running" && (
            <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin text-indigo-400" />
          )}
          <span className="rounded bg-zinc-800 px-1.5 py-0.5 text-[10px] font-medium uppercase text-zinc-300">
            {job.kind}
          </span>
          <span className="truncate font-medium text-white">{job.library_name}</span>
        </div>
        <span className="shrink-0 tabular-nums text-zinc-400">
          {job.progress_total > 0
            ? `${job.progress_current} / ${job.progress_total}`
            : job.status}
        </span>
      </div>

      {(job.status === "running" || job.status === "queued") && (
        <div className="h-1.5 w-full overflow-hidden rounded-full bg-zinc-800">
          <div
            className="h-full bg-indigo-500 transition-all duration-300"
            style={{ width: `${Math.max(4, pct)}%` }}
          />
        </div>
      )}

      {job.message && <div className="truncate text-[11px] text-zinc-500">{job.message}</div>}
    </div>
  );
}
