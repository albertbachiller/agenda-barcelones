use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub id: String,
    pub title: String,
    pub start_date: String,
    pub end_date: Option<String>,
    pub municipality: String,
    pub venue: Option<String>,
    pub category: Option<String>,
    pub is_free: bool,
    pub url: Option<String>,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncMeta {
    pub updated_at: String,
    pub total_events: usize,
    pub merged_duplicates: usize,
}
