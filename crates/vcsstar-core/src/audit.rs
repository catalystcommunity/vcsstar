//! Read a repository from cold storage in isolation from all warm caches.
use std::path::Path;
use std::process::Command;

use diesel::prelude::*;
use uuid::Uuid;
use vcsstar_db::schema::{repos, storage_audit_settings as settings_table};
use vcsstar_store::{refs, segments};
use vcsstar_types::AuditSettings;
use vcsstar_vcs::{GitBackend, RevId, VcsBackend};

use crate::{App, Error};

pub fn settings(conn: &mut PgConnection) -> Result<AuditSettings, Error> {
    let (schedule, multiplier): (String, i32) = settings_table::table
        .select((
            settings_table::schedule,
            settings_table::parallelism_multiplier,
        ))
        .first(conn)?;
    Ok(AuditSettings {
        schedule,
        parallelism_multiplier: multiplier as u64,
    })
}

pub fn parse_schedule(pattern: &str) -> Result<croner::Cron, Error> {
    if pattern.split_whitespace().count() != 5 {
        return Err(Error::invalid(
            "expected five UTC cron fields: minute hour day month weekday",
        ));
    }
    pattern
        .parse()
        .map_err(|e| Error::invalid(format!("invalid audit schedule: {e}")))
}

pub fn due(pattern: &str, unix_minute: i64) -> Result<bool, Error> {
    let time = chrono::DateTime::from_timestamp(unix_minute * 60, 0)
        .ok_or_else(|| Error::invalid("audit time out of range"))?;
    parse_schedule(pattern)?
        .is_time_matching(&time)
        .map_err(Error::internal)
}

fn check_git(dir: &Path, args: &[&str]) -> anyhow::Result<()> {
    let output = Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .args(args)
        .output()?;
    if !output.status.success() {
        anyhow::bail!(
            "git {} failed: {} {}",
            args[0],
            String::from_utf8_lossy(&output.stdout).trim(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

fn verify(
    store: &dyn segments::SegmentStore,
    manifest: &[segments::Segment],
    refs: &[(String, RevId)],
    branch: &str,
) -> anyhow::Result<()> {
    let scratch = tempfile::tempdir()?;
    let dir = scratch.path();
    let backend = GitBackend::new(None);
    backend.init(dir)?;
    for segment in manifest {
        let bytes = store.get(&segment.object_key)?;
        let hash = &segment.content_hash;
        if bytes.len() as i64 != segment.size
            || bytes.len() < 20
            || hex::encode(&bytes[bytes.len() - 20..]) != *hash
            || !segment.object_key.ends_with(&format!("/pack-{hash}.pack"))
        {
            anyhow::bail!("pack size or checksum mismatch: {}", segment.object_key);
        }
        let pack = dir.join("objects/pack").join(format!("pack-{hash}.pack"));
        std::fs::write(&pack, bytes)?;
        let idx = pack.with_extension("idx");
        std::fs::write(&idx, store.get(&segments::idx_key(&segment.object_key))?)?;
        check_git(
            dir,
            &[
                "verify-pack",
                idx.to_str()
                    .ok_or_else(|| anyhow::anyhow!("invalid temporary path"))?,
            ],
        )?;
        if segment.has_bitmap {
            let bitmap = store.get(&segments::bitmap_key(&segment.object_key))?;
            std::fs::write(pack.with_extension("bitmap"), bitmap)?;
        }
    }
    backend.write_refs(dir, refs, branch)?;
    check_git(dir, &["fsck", "--full", "--no-dangling", "--no-progress"])
}

pub fn repository(app: &App, repo: Uuid) -> anyhow::Result<()> {
    let store = app
        .store
        .segment_store()
        .ok_or_else(|| anyhow::anyhow!("no segment store configured"))?;
    // Repack can remove superseded objects between the snapshot and the read.
    // Retry once if the manifest changed during an unsuccessful verification.
    for attempt in 0..2 {
        let (manifest, refs, branch) = app
            .conn()?
            .build_transaction()
            .repeatable_read()
            .read_only()
            .run::<_, anyhow::Error, _>(|conn| {
                let branch = repos::table
                    .find(repo)
                    .select(repos::default_branch)
                    .first::<String>(conn)?;
                Ok((
                    segments::manifest(conn, repo)?,
                    refs::load(conn, repo)?,
                    branch,
                ))
            })?;
        let result = verify(store.as_ref(), &manifest, &refs, &branch);
        if result.is_ok() || attempt == 1 {
            return result;
        }
        let current = segments::manifest(&mut *app.conn()?, repo)?;
        if current
            .iter()
            .map(|r| r.ordinal)
            .eq(manifest.iter().map(|r| r.ordinal))
        {
            return result;
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use segments::{MemoryStore, Segment, SegmentStore};

    #[test]
    fn matches_utc_minutes() {
        let sunday = chrono::DateTime::parse_from_rfc3339("2026-11-29T06:00:00Z")
            .unwrap()
            .timestamp()
            / 60;
        assert!(due("0 6 * * 0", sunday).unwrap());
        assert!(!due("0 6 * * 0", sunday - 1440).unwrap());
        assert!(due("*/5 * * * *", sunday + 5).unwrap());
        assert!(!due("*/5 * * * *", sunday + 4).unwrap());
        assert!(parse_schedule("66 * * * *").is_err());
    }

    #[test]
    fn verifies_only_the_stored_pack_pair_and_all_recorded_refs() {
        let scratch = tempfile::tempdir().unwrap();
        let dir = scratch.path();
        let git = |args: &[&str]| check_git(dir, args).unwrap();
        git(&["init", "-b", "main"]);
        git(&[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-m",
            "audit",
        ]);
        git(&["repack", "-ad"]);
        let files = segments::packs_in(&dir.join(".git/objects/pack"))
            .unwrap()
            .pop()
            .unwrap();
        let pack = std::fs::read(files.pack).unwrap();
        let index = std::fs::read(files.idx).unwrap();
        let repo = Uuid::now_v7();
        let key = segments::object_key(repo, &files.stem);
        let idx_key = segments::idx_key(&key);
        let manifest = [Segment {
            repo_id: repo,
            ordinal: 1,
            object_key: key.clone(),
            size: pack.len() as i64,
            content_hash: segments::pack_hash(&files.stem),
            kind: "pack".into(),
            created_at: time::OffsetDateTime::now_utc(),
            superseded_at: None,
            has_bitmap: false,
        }];
        let refs = GitBackend::new(None).list_refs(dir).unwrap();
        let store = MemoryStore::default();
        store.put(&key, &pack).unwrap();
        store.put(&idx_key, &index).unwrap();
        verify(&store, &manifest, &refs, "main").unwrap();
        let mut broken_refs = refs.clone();
        broken_refs.push(("refs/pull/12/head".into(), RevId("11".repeat(20))));
        assert!(verify(&store, &manifest, &broken_refs, "main").is_err());
        let mut corrupt = pack.clone();
        corrupt[15] ^= 1;
        store.put(&key, &corrupt).unwrap();
        assert!(verify(&store, &manifest, &refs, "main").is_err());
        store.put(&key, &pack).unwrap();
        store.delete(&idx_key).unwrap();
        assert!(verify(&store, &manifest, &refs, "main").is_err());
        store.delete(&key).unwrap();
        assert!(verify(&store, &manifest, &refs, "main").is_err());
    }
}
