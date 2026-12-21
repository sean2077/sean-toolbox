//! GitHub private repository synchronization via system `git` CLI with
//! programmatic structural merge (no raw Git conflict markers on disk).

use crate::storage::{
    MemoStore, RepoMeta, load_items_from_dir, local_dir, repo_dir, repo_images_dir, repo_items_dir,
    validate_image_hash, write_atomic,
};
use std::{
    collections::{BTreeMap, HashSet},
    ffi::OsStr,
    fs,
    path::Path,
    process::{Command, Stdio},
};
use toolbox_core::memos::{CONFLICT_COPY_TAG, MemoItem};
use uuid::Uuid;

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SyncState {
    pub pending_push: bool,
    pub last_sync_at: Option<u64>,
    pub last_sync_error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub pulled: bool,
    pub pushed: bool,
    pub conflict_copies: usize,
    pub message: String,
}

pub fn load_sync_state(root: &Path) -> SyncState {
    let path = local_dir(root).join("sync_state.json");
    fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn save_sync_state(root: &Path, state: &SyncState) -> Result<(), String> {
    let path = local_dir(root).join("sync_state.json");
    let mut bytes = serde_json::to_vec_pretty(state).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    write_atomic(&path, &bytes)
}

fn run_git<I, S>(dir: &Path, args: I) -> Result<String, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd
        .output()
        .map_err(|e| format!("Failed to invoke git: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        Err(if detail.is_empty() {
            format!("git exited with status {}", output.status)
        } else {
            detail
        })
    }
}

fn ensure_repo_initialized(repo: &Path, repo_url: &str, branch: &str) -> Result<(), String> {
    if !repo.join(".git").exists() {
        run_git(repo, ["init", "-b", branch]).or_else(|_| {
            run_git(repo, ["init"])?;
            run_git(
                repo,
                ["symbolic-ref", "HEAD", &format!("refs/heads/{branch}")],
            )
        })?;
    }
    // Always configure local git identity & line-ending safety so commits work
    // even on fresh machines without global git config.
    if run_git(repo, ["config", "--local", "user.name"]).is_err() {
        run_git(repo, ["config", "--local", "user.name", "Sean Toolbox"])?;
    }
    if run_git(repo, ["config", "--local", "user.email"]).is_err() {
        run_git(
            repo,
            [
                "config",
                "--local",
                "user.email",
                "memos@sean-toolbox.local",
            ],
        )?;
    }
    let _ = run_git(repo, ["config", "--local", "core.autocrlf", "false"]);
    let _ = run_git(repo, ["config", "--local", "core.quotepath", "false"]);

    match run_git(repo, ["remote", "get-url", "origin"]) {
        Ok(existing) if existing == repo_url => {}
        Ok(_) => {
            run_git(repo, ["remote", "set-url", "origin", repo_url])?;
        }
        Err(_) => {
            run_git(repo, ["remote", "add", "origin", repo_url])?;
        }
    }
    Ok(())
}

fn has_head(repo: &Path) -> bool {
    run_git(repo, ["rev-parse", "--verify", "HEAD"]).is_ok()
}

fn commit_working_tree(repo: &Path, message: &str) -> Result<bool, String> {
    let meta_path = repo.join("meta.json");
    if !meta_path.exists() {
        let bytes = serde_json::to_vec_pretty(&RepoMeta::default()).map_err(|e| e.to_string())?;
        write_atomic(&meta_path, &bytes)?;
    }
    run_git(repo, ["add", "-A"])?;
    let status = run_git(repo, ["status", "--porcelain"])?;
    if status.is_empty() && has_head(repo) {
        return Ok(false);
    }
    if status.is_empty() && !has_head(repo) {
        run_git(repo, ["commit", "--allow-empty", "-m", message])?;
        return Ok(true);
    }
    run_git(repo, ["commit", "-m", message])?;
    Ok(true)
}

fn is_ancestor(repo: &Path, ancestor: &str, descendant: &str) -> bool {
    run_git(repo, ["merge-base", "--is-ancestor", ancestor, descendant]).is_ok()
}

fn extract_tree_to_dir(repo: &Path, rev: &str, target: &Path) -> Result<(), String> {
    // Export `items/` and `images/` cleanly using git plumbing without touching
    // the active working tree.
    let list = run_git(repo, ["ls-tree", "-r", "--name-only", rev])?;
    for rel in list.lines() {
        let rel = rel.trim();
        if rel.is_empty()
            || rel.starts_with('/')
            || rel.contains("..")
            || (!rel.starts_with("items/") && !rel.starts_with("images/") && rel != "meta.json")
        {
            continue;
        }
        let spec = format!("{rev}:{rel}");
        let mut cmd = Command::new("git");
        cmd.current_dir(repo)
            .args(["cat-file", "blob", &spec])
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let output = cmd.output().map_err(|e| e.to_string())?;
        if !output.status.success() {
            continue;
        }
        let dest = target.join(rel);
        write_atomic(&dest, &output.stdout)?;
    }
    Ok(())
}

/// Synchronize the `repo/` working tree against the configured GitHub repository.
pub fn sync_repository(
    store: &mut MemoStore,
    repo_url: &str,
    branch: &str,
    now: u64,
) -> Result<SyncReport, String> {
    let repo_url = repo_url.trim();
    if repo_url.is_empty() {
        return Err("Sync repository URL is not configured".into());
    }
    let branch = branch.trim();
    let repo = repo_dir(store.root());
    ensure_repo_initialized(&repo, repo_url, branch)?;

    let local_committed = commit_working_tree(&repo, "sync: update local memos")?;

    // Check if remote branch exists via fetch.
    let fetch_result = run_git(&repo, ["fetch", "--no-tags", "origin", branch]);
    let remote_head = match fetch_result {
        Ok(_) => run_git(&repo, ["rev-parse", "--verify", "FETCH_HEAD"]).ok(),
        Err(err) => {
            // If the remote repository is brand new and has no matching branch yet,
            // verify with `ls-remote --heads` before assuming empty remote.
            let ls = run_git(&repo, ["ls-remote", "--heads", "origin", branch]);
            match ls {
                Ok(out) if out.is_empty() => None,
                _ => return Err(format!("Git fetch failed: {err}")),
            }
        }
    };

    let Some(remote_sha) = remote_head else {
        // Brand new empty remote branch: push our local branch.
        if !has_head(&repo) {
            commit_working_tree(&repo, "sync: initialize memos repository")?;
        }
        run_git(
            &repo,
            ["push", "-u", "origin", &format!("HEAD:refs/heads/{branch}")],
        )?;
        return Ok(SyncReport {
            pulled: false,
            pushed: true,
            conflict_copies: 0,
            message: "Initialized remote repository".into(),
        });
    };

    let local_sha = run_git(&repo, ["rev-parse", "--verify", "HEAD"])?;
    if local_sha == remote_sha {
        return Ok(SyncReport {
            pulled: false,
            pushed: false,
            conflict_copies: 0,
            message: if local_committed {
                "Up to date".into()
            } else {
                "Already up to date".into()
            },
        });
    }

    if is_ancestor(&repo, &local_sha, &remote_sha) {
        // Pure fast-forward pull.
        run_git(&repo, ["merge", "--ff-only", &remote_sha])?;
        store.reload()?;
        return Ok(SyncReport {
            pulled: true,
            pushed: false,
            conflict_copies: 0,
            message: "Pulled remote updates".into(),
        });
    }

    if is_ancestor(&repo, &remote_sha, &local_sha) {
        // Pure fast-forward push.
        run_git(
            &repo,
            ["push", "origin", &format!("HEAD:refs/heads/{branch}")],
        )?;
        return Ok(SyncReport {
            pulled: false,
            pushed: true,
            conflict_copies: 0,
            message: "Pushed local updates".into(),
        });
    }

    // Diverged: programmatic structural merge so Git never leaves conflict markers.
    let merge_base = run_git(&repo, ["merge-base", &local_sha, &remote_sha]).ok();
    let conflict_copies = programmatic_merge(
        store,
        &repo,
        &local_sha,
        &remote_sha,
        merge_base.as_deref(),
        now,
    )?;

    // Push merged commit.
    run_git(
        &repo,
        ["push", "origin", &format!("HEAD:refs/heads/{branch}")],
    )?;
    store.reload()?;

    Ok(SyncReport {
        pulled: true,
        pushed: true,
        conflict_copies,
        message: if conflict_copies > 0 {
            format!("Merged with {conflict_copies} conflict copy(s)")
        } else {
            "Merged local and remote updates".into()
        },
    })
}

fn programmatic_merge(
    store: &MemoStore,
    repo: &Path,
    local_sha: &str,
    remote_sha: &str,
    base_sha: Option<&str>,
    now: u64,
) -> Result<usize, String> {
    let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let base_dir = temp.path().join("base");
    let local_dir_snap = temp.path().join("local");
    let remote_dir_snap = temp.path().join("remote");

    if let Some(base) = base_sha {
        extract_tree_to_dir(repo, base, &base_dir)?;
    }
    extract_tree_to_dir(repo, local_sha, &local_dir_snap)?;
    extract_tree_to_dir(repo, remote_sha, &remote_dir_snap)?;

    let mut base_items = BTreeMap::new();
    let mut local_items = BTreeMap::new();
    let mut remote_items = BTreeMap::new();
    load_items_from_dir(&base_dir.join("items"), false, &mut base_items)?;
    load_items_from_dir(&local_dir_snap.join("items"), false, &mut local_items)?;
    load_items_from_dir(&remote_dir_snap.join("items"), false, &mut remote_items)?;

    let all_ids: HashSet<String> = local_items
        .keys()
        .chain(remote_items.keys())
        .cloned()
        .collect();

    let mut merged: BTreeMap<String, MemoItem> = BTreeMap::new();
    let mut conflict_copies = 0usize;

    for id in all_ids {
        let b = base_items.get(&id);
        let l = local_items.get(&id);
        let r = remote_items.get(&id);
        match (l, r) {
            (Some(li), None) => {
                // Only on local side (either created locally, or removed remotely without tombstone).
                if b != Some(li) {
                    merged.insert(id, li.clone());
                } else {
                    // Unchanged locally since base and gone remotely: respect remote removal.
                }
            }
            (None, Some(ri)) => {
                if b != Some(ri) {
                    merged.insert(id, ri.clone());
                }
            }
            (Some(li), Some(ri)) => {
                if li == ri {
                    merged.insert(id, li.clone());
                } else if b == Some(li) {
                    // Only remote changed.
                    merged.insert(id, ri.clone());
                } else if b == Some(ri) {
                    // Only local changed.
                    merged.insert(id, li.clone());
                } else {
                    // Both sides modified the same item offline!
                    let (winner, loser) = if li.updated_at > ri.updated_at
                        || (li.updated_at == ri.updated_at && li.content_hash >= ri.content_hash)
                    {
                        (li.clone(), ri.clone())
                    } else {
                        (ri.clone(), li.clone())
                    };
                    merged.insert(id, winner.clone());

                    // Preserve the older version as a conflict copy if it has distinct live content.
                    if loser.is_live() && same_visible_content(&winner, &loser).not() {
                        let copy_id = Uuid::new_v4().to_string();
                        let mut copy = loser;
                        copy.id = copy_id.clone();
                        copy.updated_at = now;
                        if !copy.tags.iter().any(|t| t == CONFLICT_COPY_TAG) {
                            copy.tags.push(CONFLICT_COPY_TAG.into());
                        }
                        merged.insert(copy_id, copy);
                        conflict_copies += 1;
                    }
                }
            }
            (None, None) => {}
        }
    }

    // Rewrite repo/items/ cleanly to exact merged set.
    let items_dir = repo_items_dir(store.root());
    if let Ok(existing) = fs::read_dir(&items_dir) {
        for entry in existing.flatten() {
            let p = entry.path();
            if p.extension().and_then(|s| s.to_str()) == Some("json") {
                let _ = fs::remove_file(p);
            }
        }
    }
    let mut needed_images = HashSet::new();
    for item in merged.values() {
        if !item.purged
            && let Some(hash) = &item.image_hash
            && validate_image_hash(hash).is_ok()
        {
            needed_images.insert(hash.clone());
        }
        let mut bytes = serde_json::to_vec_pretty(item).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        write_atomic(&items_dir.join(format!("{}.json", item.id)), &bytes)?;
    }

    // Ensure every referenced image is present in repo/images/ (copying from remote if needed).
    let images_dir = repo_images_dir(store.root());
    for hash in &needed_images {
        let dest = images_dir.join(format!("{hash}.png"));
        if !dest.exists() {
            let remote_img = remote_dir_snap.join("images").join(format!("{hash}.png"));
            if remote_img.is_file() {
                let bytes = fs::read(&remote_img).map_err(|e| e.to_string())?;
                write_atomic(&dest, &bytes)?;
            } else {
                let local_img = local_dir_snap.join("images").join(format!("{hash}.png"));
                if local_img.is_file() {
                    let bytes = fs::read(&local_img).map_err(|e| e.to_string())?;
                    write_atomic(&dest, &bytes)?;
                }
            }
        }
    }
    if let Ok(existing) = fs::read_dir(&images_dir) {
        for entry in existing.flatten() {
            let p = entry.path();
            if p.extension().and_then(|s| s.to_str()) == Some("png")
                && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
                && !needed_images.contains(stem)
            {
                let _ = fs::remove_file(p);
            }
        }
    }

    // Create a clean 2-parent Git merge commit via plumbing so Git never enters MERGING state.
    run_git(repo, ["add", "-A"])?;
    let tree = run_git(repo, ["write-tree"])?;
    let commit = run_git(
        repo,
        [
            "commit-tree",
            &tree,
            "-p",
            local_sha,
            "-p",
            remote_sha,
            "-m",
            "sync: merge memos",
        ],
    )?;
    run_git(repo, ["reset", "--hard", &commit])?;
    Ok(conflict_copies)
}

fn same_visible_content(a: &MemoItem, b: &MemoItem) -> bool {
    a.kind == b.kind
        && a.title == b.title
        && a.content == b.content
        && a.image_hash == b.image_hash
        && a.language == b.language
}

trait BoolNot {
    fn not(self) -> bool;
}
impl BoolNot for bool {
    fn not(self) -> bool {
        !self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::CreateOutcome;
    use toolbox_core::memos::{MemoDraft, MemoKind};

    #[test]
    fn two_machines_sync_and_create_conflict_copy_without_git_conflicts() {
        let tmp = tempfile::tempdir().unwrap();
        let bare = tmp.path().join("remote.git");
        fs::create_dir_all(&bare).unwrap();
        run_git(&bare, ["init", "--bare"]).unwrap();
        let url = bare.to_string_lossy().into_owned();

        let pc_a_dir = tmp.path().join("pc_a");
        let pc_b_dir = tmp.path().join("pc_b");
        let mut a = MemoStore::open(pc_a_dir).unwrap();
        let mut b = MemoStore::open(pc_b_dir).unwrap();

        // PC A creates memo #1 and pushes to brand-new remote.
        let m1 = match a
            .create(
                MemoDraft {
                    kind: MemoKind::Text,
                    title: "Addr".into(),
                    content: "v1".into(),
                    ..Default::default()
                },
                100,
            )
            .unwrap()
        {
            CreateOutcome::Created(i) => i,
            _ => panic!("expected create"),
        };
        let r1 = sync_repository(&mut a, &url, "main", 101).unwrap();
        assert!(r1.pushed);

        // PC B pulls memo #1.
        let r2 = sync_repository(&mut b, &url, "main", 102).unwrap();
        assert!(r2.pulled);
        assert_eq!(b.live_count(), 1);
        assert_eq!(b.get(&m1.id).unwrap().content, "v1");

        // Offline concurrent edits on both sides:
        // - PC A edits m1 -> "v2-from-A" (older timestamp 200) and adds m2
        // - PC B edits m1 -> "v2-from-B" (newer timestamp 300) and adds m3
        a.update(
            &m1.id,
            MemoDraft {
                kind: MemoKind::Text,
                title: "Addr".into(),
                content: "v2-from-A".into(),
                ..Default::default()
            },
            200,
        )
        .unwrap();
        a.create(
            MemoDraft {
                kind: MemoKind::Text,
                title: "Only A".into(),
                content: "from A".into(),
                ..Default::default()
            },
            201,
        )
        .unwrap();

        b.update(
            &m1.id,
            MemoDraft {
                kind: MemoKind::Text,
                title: "Addr".into(),
                content: "v2-from-B".into(),
                ..Default::default()
            },
            300,
        )
        .unwrap();
        b.create(
            MemoDraft {
                kind: MemoKind::Text,
                title: "Only B".into(),
                content: "from B".into(),
                ..Default::default()
            },
            301,
        )
        .unwrap();

        // PC A pushes first.
        sync_repository(&mut a, &url, "main", 310).unwrap();
        // PC B syncs -> diverged -> programmatic merge creates 1 conflict copy!
        let merge_report = sync_repository(&mut b, &url, "main", 320).unwrap();
        assert!(merge_report.pulled && merge_report.pushed);
        assert_eq!(merge_report.conflict_copies, 1);
        // PC B has m1 (v2-from-B), conflict copy (v2-from-A), Only A, Only B = 4 live items.
        assert_eq!(b.live_count(), 4);
        assert_eq!(b.get(&m1.id).unwrap().content, "v2-from-B");
        assert!(
            b.items()
                .values()
                .any(|i| i.content == "v2-from-A" && i.tags.iter().any(|t| t == CONFLICT_COPY_TAG))
        );

        // PC A pulls the merged state cleanly via fast-forward.
        let final_a = sync_repository(&mut a, &url, "main", 330).unwrap();
        assert!(final_a.pulled);
        assert_eq!(a.live_count(), 4);
        assert_eq!(a.get(&m1.id).unwrap().content, "v2-from-B");
    }
}
