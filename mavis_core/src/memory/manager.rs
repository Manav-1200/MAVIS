// mavis_core/src/memory/manager.rs

use crate::memory::entities::EntityStore;
use crate::memory::long_term::LongTermMemory;
use crate::memory::recall::RecallStore;
use crate::memory::working::WorkingMemory;
use log::info;
use std::path::Path;
use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};

#[derive(Clone)]
pub struct MemoryManager {
    pub working: Arc<RwLock<WorkingMemory>>,
    /// Searchable memory — what the user said, and what MAVIS replied.
    pub recall: Arc<Mutex<RecallStore>>,
    /// Daily summaries, consolidated from recall before decay removes it.
    pub long_term: Arc<Mutex<LongTermMemory>>,
    /// Projects, apps and files the user works with, and what co-occurs.
    pub entities: Arc<Mutex<EntityStore>>,
    working_file: std::path::PathBuf,
}

impl MemoryManager {
    pub fn new(data_dir: &Path) -> anyhow::Result<Self> {
        std::fs::create_dir_all(data_dir)?;
        let recall_db = data_dir.join("recall.db");
        let long_term_db = data_dir.join("long_term.db");
        let entities_db = data_dir.join("entities.db");
        let working_file = data_dir.join("working_memory.json");

        let working = if working_file.exists() {
            match std::fs::read_to_string(&working_file) {
                Ok(json) => match WorkingMemory::from_json(&json) {
                    Ok(mut wm) => {
                        let dropped = wm.start_new_session();
                        if dropped > 0 {
                            info!(
                                "Memory: starting a fresh conversation ({} events from the last session set aside)",
                                dropped
                            );
                        }
                        if let Some(bad) = wm.sanitize() {
                            log::warn!(
                                "Memory: discarded stored user name {:?} — learned by an older build's rules; say \"my name is …\" again",
                                bad
                            );
                        }
                        info!(
                            "Memory: restored working memory from snapshot ({} events, user={:?})",
                            wm.events.len(),
                            wm.user_name
                        );
                        wm
                    }
                    Err(e) => {
                        log::warn!("Memory: failed to parse working memory snapshot: {}", e);
                        WorkingMemory::new()
                    }
                },
                Err(e) => {
                    log::warn!("Memory: failed to read working memory snapshot: {}", e);
                    WorkingMemory::new()
                }
            }
        } else {
            WorkingMemory::new()
        };

        // Prune expired memories once at startup — cheap, and keeps old
        // chatter from crowding out real matches in search results.
        let recall_store = RecallStore::new(&recall_db)?;
        if let Err(e) = recall_store.purge_expired() {
            log::warn!("Memory: purge failed: {}", e);
        }
        match recall_store.purge_by_current_rules() {
            Ok(n) if n > 0 => info!("Memory: dropped {} stored questions — not memories", n),
            Ok(_) => {}
            Err(e) => log::warn!("Memory: rule purge failed: {}", e),
        }

        Ok(Self {
            working: Arc::new(RwLock::new(working)),
            recall: Arc::new(Mutex::new(recall_store)),
            long_term: Arc::new(Mutex::new(LongTermMemory::new(&long_term_db)?)),
            entities: Arc::new(Mutex::new(EntityStore::new(&entities_db)?)),
            working_file,
        })
    }

    /// Serialize working memory to disk for session recovery. Written
    /// beside it and moved into place, so MAVIS ended mid-write leaves the
    /// last whole copy, never half of one.
    pub async fn save_working(&self) -> anyhow::Result<()> {
        let wm = self.working.read().await;
        let json = wm.to_json()?;
        drop(wm);
        let partial = self.working_file.with_extension("json.partial");
        tokio::fs::write(&partial, json).await?;
        tokio::fs::rename(&partial, &self.working_file).await?;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    /// Working memory comes back as it was saved, with nothing half-written
    /// left beside it.
    #[tokio::test]
    async fn working_memory_is_saved_whole() {
        let dir = std::env::temp_dir().join(format!("mavis_memory_save_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let memory = MemoryManager::new(&dir).unwrap();
        memory.working.write().await.user_name = Some("Alpha".into());
        memory.working.write().await.user_name_verified = true;
        memory.save_working().await.unwrap();
        assert!(!dir.join("working_memory.json.partial").exists());
        let again = MemoryManager::new(&dir).unwrap();
        assert_eq!(again.working.read().await.user_name.as_deref(), Some("Alpha"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}