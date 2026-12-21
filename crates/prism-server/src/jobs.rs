use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use prism_core::models::JobRecord;
use prism_core::{AppConfig, Database};
use prism_metadata::providers::ProviderConfig;
use tokio::sync::{broadcast, Mutex, Notify};
use tracing::{error, info};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    Scan,
    Thumbnails,
    Scrape,
}

impl JobKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            JobKind::Scan => "scan",
            JobKind::Thumbnails => "thumbnails",
            JobKind::Scrape => "scrape",
        }
    }
}

struct QueuedTask {
    job_id: String,
    kind: JobKind,
    library_id: String,
}

/// Automated background task queue with deduplication, live SSE progress broadcasting,
/// startup catch-up scan, post-scan auto-thumbnails & auto-scrape chaining, and periodic sync.
#[derive(Clone)]
pub struct JobManager {
    db: Database,
    config: AppConfig,
    jobs: Arc<Mutex<VecDeque<JobRecord>>>,
    queue: Arc<Mutex<VecDeque<QueuedTask>>>,
    notify: Arc<Notify>,
    events: broadcast::Sender<JobRecord>,
}

impl JobManager {
    pub fn new(db: Database, config: AppConfig, events: broadcast::Sender<JobRecord>) -> Self {
        let mgr = Self {
            db,
            config,
            jobs: Arc::new(Mutex::new(VecDeque::new())),
            queue: Arc::new(Mutex::new(VecDeque::new())),
            notify: Arc::new(Notify::new()),
            events,
        };

        // Sequential background worker (eliminates SQLite write lock contention & keeps disk I/O steady)
        let worker = mgr.clone();
        tokio::spawn(async move {
            worker.worker_loop().await;
        });

        // Automated startup catch-up + periodic 15-minute incremental sync across all libraries
        let scheduler = mgr.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(4)).await;
            scheduler.enqueue_all_libraries(JobKind::Scan).await;

            let mut ticker = tokio::time::interval(Duration::from_secs(15 * 60));
            ticker.tick().await; // skip immediate tick
            loop {
                ticker.tick().await;
                scheduler.enqueue_all_libraries(JobKind::Scan).await;
            }
        });

        mgr
    }

    pub async fn list_jobs(&self) -> Vec<JobRecord> {
        self.jobs.lock().await.iter().cloned().collect()
    }

    pub async fn enqueue_all_libraries(&self, kind: JobKind) {
        if let Ok(libs) = self.db.list_all_libraries().await {
            for lib in libs {
                let _ = self.enqueue(kind, lib.id, lib.name).await;
            }
        }
    }

    pub async fn enqueue(&self, kind: JobKind, library_id: String, library_name: String) -> JobRecord {
        let kind_str = kind.as_str();
        {
            let jobs = self.jobs.lock().await;
            if let Some(existing) = jobs.iter().find(|j| {
                j.library_id == library_id
                    && j.kind == kind_str
                    && (j.status == "queued" || j.status == "running")
            }) {
                return existing.clone();
            }
        }

        let record = JobRecord {
            id: Uuid::new_v4().to_string(),
            kind: kind_str.to_string(),
            library_id: library_id.clone(),
            library_name,
            status: "queued".to_string(),
            progress_current: 0,
            progress_total: 0,
            message: None,
            created_at: Utc::now().to_rfc3339(),
            started_at: None,
            finished_at: None,
        };

        {
            let mut jobs = self.jobs.lock().await;
            jobs.push_front(record.clone());
            while jobs.len() > 30 {
                jobs.pop_back();
            }
        }

        {
            let mut q = self.queue.lock().await;
            q.push_back(QueuedTask {
                job_id: record.id.clone(),
                kind,
                library_id,
            });
        }

        let _ = self.events.send(record.clone());
        self.notify.notify_one();
        record
    }

    async fn update_job<F>(&self, job_id: &str, f: F)
    where
        F: FnOnce(&mut JobRecord),
    {
        let updated = {
            let mut jobs = self.jobs.lock().await;
            if let Some(j) = jobs.iter_mut().find(|j| j.id == job_id) {
                f(j);
                Some(j.clone())
            } else {
                None
            }
        };
        if let Some(rec) = updated {
            let _ = self.events.send(rec);
        }
    }

    async fn worker_loop(&self) {
        loop {
            let task = { self.queue.lock().await.pop_front() };
            let Some(task) = task else {
                self.notify.notified().await;
                continue;
            };

            let started = Utc::now().to_rfc3339();
            self.update_job(&task.job_id, |j| {
                j.status = "running".to_string();
                j.started_at = Some(started);
            })
            .await;

            match task.kind {
                JobKind::Scan => self.run_scan(&task).await,
                JobKind::Thumbnails => self.run_thumbnails(&task).await,
                JobKind::Scrape => self.run_scrape(&task).await,
            }
        }
    }

    async fn run_scan(&self, task: &QueuedTask) {
        let mgr = self.clone();
        let job_id = task.job_id.clone();
        let res = prism_scanner::scan_library_with_progress(
            self.db.clone(),
            task.library_id.clone(),
            move |cur, total, msg| {
                let mgr = mgr.clone();
                let job_id = job_id.clone();
                tokio::spawn(async move {
                    mgr.update_job(&job_id, |j| {
                        j.progress_current = cur;
                        j.progress_total = total;
                        j.message = Some(msg);
                    })
                    .await;
                });
            },
        )
        .await;

        match res {
            Ok(summary) => {
                let done_at = Utc::now().to_rfc3339();
                self.update_job(&task.job_id, |j| {
                    j.status = "completed".to_string();
                    j.progress_current = summary.scanned_files;
                    j.progress_total = summary.scanned_files;
                    j.message = Some(format!(
                        "{} files ({} updated, {} removed)",
                        summary.scanned_files, summary.added_or_updated, summary.removed
                    ));
                    j.finished_at = Some(done_at);
                })
                .await;

                // Automatically chain thumbnails + metadata scrape when library has missing thumbs or new items
                if let Ok(Some(lib)) = self.db.get_library_by_id(&task.library_id).await {
                    if let Ok(missing) = self.db.list_items_missing_thumbs(&task.library_id).await {
                        if !missing.is_empty() {
                            let _ = self
                                .enqueue(JobKind::Thumbnails, lib.id.clone(), lib.name.clone())
                                .await;
                        }
                    }
                    if summary.added_or_updated > 0 {
                        let _ = self
                            .enqueue(JobKind::Scrape, lib.id.clone(), lib.name.clone())
                            .await;
                    }
                }
            }
            Err(e) => {
                error!(library_id = %task.library_id, error = %e, "scan job failed");
                let done_at = Utc::now().to_rfc3339();
                self.update_job(&task.job_id, |j| {
                    j.status = "failed".to_string();
                    j.message = Some(e.to_string());
                    j.finished_at = Some(done_at);
                })
                .await;
            }
        }
    }

    async fn run_thumbnails(&self, task: &QueuedTask) {
        let mgr = self.clone();
        let job_id = task.job_id.clone();
        let res = prism_scanner::generate_thumbnails_with_progress(
            self.db.clone(),
            self.config.clone(),
            task.library_id.clone(),
            move |cur, total, msg| {
                let mgr = mgr.clone();
                let job_id = job_id.clone();
                tokio::spawn(async move {
                    mgr.update_job(&job_id, |j| {
                        j.progress_current = cur;
                        j.progress_total = total;
                        j.message = Some(msg);
                    })
                    .await;
                });
            },
        )
        .await;

        match res {
            Ok(generated) => {
                let done_at = Utc::now().to_rfc3339();
                self.update_job(&task.job_id, |j| {
                    j.status = "completed".to_string();
                    j.progress_current = j.progress_total.max(generated);
                    j.message = Some(format!("{generated} thumbnails ready"));
                    j.finished_at = Some(done_at);
                })
                .await;
                info!(library_id = %task.library_id, generated, "thumbnails job finished");
            }
            Err(e) => {
                let done_at = Utc::now().to_rfc3339();
                self.update_job(&task.job_id, |j| {
                    j.status = "failed".to_string();
                    j.message = Some(e.to_string());
                    j.finished_at = Some(done_at);
                })
                .await;
            }
        }
    }

    async fn run_scrape(&self, task: &QueuedTask) {
        let settings = self.db.get_all_settings().await.unwrap_or_default();
        let provider_cfg = ProviderConfig::from_settings(&settings);
        let mgr = self.clone();
        let job_id = task.job_id.clone();

        let res = prism_metadata::scrape_library_with_progress(
            &self.db,
            &self.config,
            &task.library_id,
            &provider_cfg,
            move |cur, total, title| {
                let mgr = mgr.clone();
                let job_id = job_id.clone();
                tokio::spawn(async move {
                    mgr.update_job(&job_id, |j| {
                        j.progress_current = cur;
                        j.progress_total = total;
                        j.message = Some(title);
                    })
                    .await;
                });
            },
        )
        .await;

        match res {
            Ok(summary) => {
                let done_at = Utc::now().to_rfc3339();
                self.update_job(&task.job_id, |j| {
                    j.status = "completed".to_string();
                    j.progress_current = summary.total_checked;
                    j.progress_total = summary.total_checked;
                    j.message = Some(format!(
                        "{} matched · {} review · {} raw",
                        summary.auto_matched, summary.pending_review, summary.left_unmatched
                    ));
                    j.finished_at = Some(done_at);
                })
                .await;
            }
            Err(e) => {
                error!(library_id = %task.library_id, error = %e, "scrape job failed");
                let done_at = Utc::now().to_rfc3339();
                self.update_job(&task.job_id, |j| {
                    j.status = "failed".to_string();
                    j.message = Some(e.to_string());
                    j.finished_at = Some(done_at);
                })
                .await;
            }
        }
    }
}
