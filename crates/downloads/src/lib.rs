use outpost_shared::DownloadPhase;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadTask {
    pub id: Uuid,
    pub file_name: String,
    pub source: String,
    pub total_bytes: u64,
    pub downloaded_bytes: u64,
    pub bytes_per_sec: u64,
    pub expected_sha256: Option<String>,
    pub phase: DownloadPhase,
    pub error: Option<String>,
}

impl DownloadTask {
    pub fn progress_percent(&self) -> f32 {
        if self.total_bytes == 0 {
            return 0.0;
        }
        ((self.downloaded_bytes as f64 / self.total_bytes as f64) * 100.0).min(100.0) as f32
    }
}

#[derive(Debug, Default)]
pub struct DownloadQueue {
    tasks: Vec<DownloadTask>,
}

impl DownloadQueue {
    pub fn enqueue(&mut self, task: DownloadTask) {
        self.tasks.push(task);
    }

    pub fn list(&self) -> &[DownloadTask] {
        &self.tasks
    }
}
