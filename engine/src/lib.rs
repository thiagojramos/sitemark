pub mod batch;
pub mod discover;
pub mod domain;
pub mod folder_convert;
pub mod imaging;
pub mod net;
pub mod search;
pub mod storage;

use std::path::Path;

pub use discover::{Candidate, FetchEvent, FetchOptions};
pub use imaging::Adjust;
pub use storage::{ConflictPolicy, SaveOutcome, Settings};

pub fn save_candidate(
    cand: &Candidate,
    dir: &Path,
    stem: &str,
    adjust: &Adjust,
    policy: ConflictPolicy,
    interactive: bool,
) -> anyhow::Result<SaveOutcome> {
    let bytes = imaging::build_ico(&cand.decoded, adjust)?;
    storage::save_ico_file(dir, stem, &bytes, policy, interactive)
}
