use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const MAX_PENDING: usize = 200;
const MAX_LEARNINGS: usize = 20;
const MAX_LEARNING_CHARS: usize = 300;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccessMode {
    Open,
    Approval,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Access {
    Allowed,
    NewRequest,
    Pending,
    Denied,
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct PendingRequest {
    repository: String,
    requested_at: u64,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Data {
    approved: BTreeSet<String>,
    denied: BTreeSet<String>,
    pending: BTreeMap<String, PendingRequest>,
    learnings: BTreeMap<String, Vec<String>>,
}

#[derive(Clone)]
pub struct Store {
    mode: AccessMode,
    path: Option<PathBuf>,
    data: Arc<Mutex<Data>>,
}

impl Store {
    pub fn load(path: &Path, mode: AccessMode, approved_owners: &[String]) -> Result<Self> {
        let mut data = match fs::read(path) {
            Ok(bytes) => serde_json::from_slice::<Data>(&bytes)
                .context("STATE_FILE의 JSON 형식을 확인하세요")?,
            Err(error) if error.kind() == ErrorKind::NotFound => Data::default(),
            Err(_) => anyhow::bail!("STATE_FILE을 읽을 수 없습니다"),
        };
        for owner in approved_owners {
            let owner = owner.trim().to_ascii_lowercase();
            if owner.is_empty() {
                continue;
            }
            data.pending.remove(&owner);
            data.denied.remove(&owner);
            data.approved.insert(owner);
        }

        let store = Self {
            mode,
            path: Some(path.to_owned()),
            data: Arc::new(Mutex::new(data)),
        };
        store.persist(&store.data.lock().expect("state lock"));
        Ok(store)
    }

    #[cfg(test)]
    pub fn in_memory(mode: AccessMode) -> Self {
        Self {
            mode,
            path: None,
            data: Arc::new(Mutex::new(Data::default())),
        }
    }

    pub fn check(&self, owner: &str, repository: &str) -> Access {
        if self.mode == AccessMode::Open {
            return Access::Allowed;
        }

        let owner = owner.to_ascii_lowercase();
        let mut data = self.data.lock().expect("state lock");
        if data.approved.contains(&owner) {
            return Access::Allowed;
        }
        if data.denied.contains(&owner) {
            return Access::Denied;
        }
        if data.pending.contains_key(&owner) {
            return Access::Pending;
        }
        if data.pending.len() >= MAX_PENDING {
            return Access::Denied;
        }

        data.pending.insert(
            owner,
            PendingRequest {
                repository: repository.to_owned(),
                requested_at: now(),
            },
        );
        self.persist(&data);
        Access::NewRequest
    }

    pub fn decide(&self, action: &str, owner: &str) -> bool {
        let owner = owner.to_ascii_lowercase();
        let mut data = self.data.lock().expect("state lock");
        match action {
            "approve" => {
                data.pending.remove(&owner);
                data.denied.remove(&owner);
                data.approved.insert(owner);
            }
            "deny" => {
                data.pending.remove(&owner);
                data.approved.remove(&owner);
                data.denied.insert(owner);
            }
            "revoke" => {
                data.approved.remove(&owner);
                data.denied.remove(&owner);
                data.pending.remove(&owner);
            }
            _ => return false,
        }
        self.persist(&data);
        true
    }

    pub fn snapshot(&self) -> Value {
        let data = self.data.lock().expect("state lock");
        let pending = data
            .pending
            .iter()
            .map(|(owner, request)| {
                json!({
                    "owner": owner,
                    "repository": request.repository,
                    "requested_at": request.requested_at,
                })
            })
            .collect::<Vec<_>>();
        json!({
            "pending": pending,
            "approved": data.approved,
            "denied": data.denied,
        })
    }

    pub fn learnings(&self, repository: &str) -> Vec<String> {
        let data = self.data.lock().expect("state lock");
        data.learnings
            .get(&repository.to_ascii_lowercase())
            .cloned()
            .unwrap_or_default()
    }

    pub fn add_learning(&self, repository: &str, text: &str) -> bool {
        let text = text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(MAX_LEARNING_CHARS)
            .collect::<String>();
        if text.is_empty() {
            return false;
        }

        let mut data = self.data.lock().expect("state lock");
        let list = data
            .learnings
            .entry(repository.to_ascii_lowercase())
            .or_default();
        if list.contains(&text) {
            return false;
        }
        if list.len() >= MAX_LEARNINGS {
            list.remove(0);
        }
        list.push(text);
        self.persist(&data);
        true
    }

    fn persist(&self, data: &Data) {
        let Some(path) = &self.path else {
            return;
        };

        let result = serde_json::to_vec_pretty(data)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| {
                let temporary = path.with_extension("tmp");
                fs::write(&temporary, bytes)?;
                fs::rename(&temporary, path)?;
                Ok(())
            });
        if let Err(error) = result {
            tracing::error!(error = %format!("{error:#}"), "상태 파일 저장 실패");
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_mode_allows_everyone() {
        let store = Store::in_memory(AccessMode::Open);
        assert_eq!(store.check("anyone", "anyone/repo"), Access::Allowed);
    }

    #[test]
    fn unknown_owner_is_recorded_once_until_the_operator_decides() {
        let store = Store::in_memory(AccessMode::Approval);
        assert_eq!(store.check("Alice", "alice/repo"), Access::NewRequest);
        assert_eq!(store.check("alice", "alice/other"), Access::Pending);
        assert_eq!(store.snapshot()["pending"][0]["owner"], "alice");

        assert!(store.decide("approve", "ALICE"));
        assert_eq!(store.check("alice", "alice/repo"), Access::Allowed);
        assert!(store.snapshot()["pending"].as_array().unwrap().is_empty());

        assert!(store.decide("deny", "alice"));
        assert_eq!(store.check("alice", "alice/repo"), Access::Denied);

        assert!(store.decide("revoke", "alice"));
        assert_eq!(store.check("alice", "alice/repo"), Access::NewRequest);
        assert!(!store.decide("unknown", "alice"));
    }

    #[test]
    fn learnings_are_normalized_deduplicated_and_bounded() {
        let store = Store::in_memory(AccessMode::Open);
        assert!(store.add_learning("Owner/Repo", "  로그  메시지는\n지적하지 마  "));
        assert!(!store.add_learning("owner/repo", "로그 메시지는 지적하지 마"));
        assert!(!store.add_learning("owner/repo", "   "));
        for index in 0..30 {
            store.add_learning("owner/repo", &format!("규칙 {index}"));
        }

        let learnings = store.learnings("OWNER/REPO");
        assert_eq!(learnings.len(), MAX_LEARNINGS);
        assert_eq!(learnings.last().unwrap(), "규칙 29");
    }

    #[test]
    fn state_survives_a_restart() {
        let directory = std::env::temp_dir().join(format!("pr-reviewer-state-{}", now()));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("state.json");

        let store = Store::load(&path, AccessMode::Approval, &["Boss".to_owned()]).unwrap();
        assert_eq!(store.check("newcomer", "newcomer/repo"), Access::NewRequest);
        store.add_learning("boss/repo", "테스트 이름은 한국어로");

        let reloaded = Store::load(&path, AccessMode::Approval, &[]).unwrap();
        assert_eq!(reloaded.check("boss", "boss/repo"), Access::Allowed);
        assert_eq!(reloaded.check("newcomer", "newcomer/repo"), Access::Pending);
        assert_eq!(reloaded.learnings("boss/repo").len(), 1);

        fs::remove_dir_all(directory).unwrap();
    }
}
