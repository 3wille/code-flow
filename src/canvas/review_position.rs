use super::review_flow::ReviewFlow;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Deserialize, Serialize)]
pub(super) struct ReviewPosition {
    flow: String,
    node: String,
    step: usize,
}

impl ReviewPosition {
    pub(super) fn path(scope: &str, merge: &str, head: &str) -> PathBuf {
        let key = Sha256::digest(serde_json::to_vec(&[scope, merge, head]).unwrap());
        crate::backend::state_dir()
            .join("review-positions")
            .join(format!("{key:x}.json"))
    }

    pub(super) fn load(path: &Path) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(path).ok()?).ok()
    }

    pub(super) fn locate(&self, flow: &ReviewFlow) -> Option<(usize, usize, usize)> {
        let group = flow.titles.iter().position(|title| title == &self.flow)?;
        let graph = flow.graphs.get(group)?.as_ref()?;
        let node = graph.nodes.iter().position(|node| node.id == self.node)?;
        graph.nodes[node].anchors.get(self.step)?;
        Some((group, node, self.step))
    }

    pub(super) fn save(path: &Path, flow: &str, node: &str, step: usize) -> io::Result<()> {
        let dir = path.parent().expect("review position has a directory");
        std::fs::create_dir_all(dir)?;
        let mut pending = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(
            &mut pending,
            &Self {
                flow: flow.into(),
                node: node.into(),
                step,
            },
        )?;
        pending.persist(path)?;
        Ok(())
    }
}
