//! スナップショット (#274) のテスト。

use std::path::Path;
use std::process::Command;

use super::*;
use crate::db::Database;

/// 曲・解析・タグ・プレイリストを持つ小さなライブラリ。
fn sample_db() -> Database {
    let db = Database::open_memory().unwrap();
    db.conn
        .execute_batch(
            "INSERT INTO tracks (track_id, persistent_id, name, artist, album_artist, album, genre, year,
                                 disc_number, disc_count, track_number, track_count, total_time_ms,
                                 rating, play_count, bpm, location_raw, location_path, compilation,
                                 file_exists, comments, key_camelot_user, date_modified)
             VALUES
               (1, 'AAA0000000000001', 'One',   'Ann',       NULL, 'First', 'House', 2001, 1, 1, 1, 2, 300000, 80, 3, 120,
                'file:///home/secretuser/Music/one.mp3', '/home/secretuser/Music/one.mp3', 0, 1, NULL, NULL, '2026-01-01T00:00:00Z'),
               (2, 'AAA0000000000002', 'Two',   'Ann',       NULL, 'First', 'House', 2001, 1, 1, 2, 2, 310000, 0, 0, NULL,
                'file:///home/secretuser/Music/two.mp3', '/home/secretuser/Music/two.mp3', 0, 0, 'nice', '8A', NULL),
               (3, 'AAA0000000000003', 'Three', 'Ann feat. B', 'Ann', 'Second', 'Techno', 2003, NULL, NULL, 1, NULL, NULL, NULL, NULL, NULL,
                NULL, '/home/secretuser/Music/three.mp3', 0, 1, NULL, NULL, NULL),
               (4, 'BBB0000000000004', 'Solo',  'Bob',       NULL, NULL, 'IDM', NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL,
                NULL, '/home/secretuser/Music/solo.mp3', 0, 1, NULL, NULL, NULL),
               (5, 'CCC0000000000005', 'Comp',  'X',         NULL, 'Hits', NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL,
                NULL, '/home/secretuser/Music/comp.mp3', 1, 1, NULL, NULL, NULL);
             INSERT INTO track_analysis (persistent_id, track_id, version, bpm, key_camelot, key_name, energy, loudness_lufs, vector, peaks)
             VALUES ('AAA0000000000001', 1, 1, 120.0049, '5A', 'C minor', 0.71234, -8.456, '[0.1,0.2]', '[0.5]'),
                    ('AAA0000000000002', 2, 1, 122.0, '9B', 'G major', NULL, NULL, '[0.3]', NULL);
             INSERT INTO tags (id, namespace, value) VALUES (1, 'mood', 'dreamy'), (2, '', 'bridge');
             INSERT INTO track_tags (track_id, tag_id) VALUES (1, 1), (1, 2);
             INSERT INTO playlists (playlist_id, persistent_id, parent_persistent_id, name, is_folder, sort_order, smart_criteria) VALUES
               (10, 'P010', NULL, 'Warmup', 0, 1, NULL),
               (20, 'P020', NULL, 'Gigs', 1, 2, NULL),
               (21, 'P021', 'P020', '2026/01 Club', 0, 3, NULL),
               (30, 'P030', NULL, 'Housey', 0, 4,
                '{\"matchAll\":true,\"rules\":[{\"field\":\"genre\",\"op\":\"is\",\"value\":\"House\"}]}');
             INSERT INTO playlist_tracks (playlist_id, track_id, sort_index) VALUES
               (10, 3, 0), (10, 1, 1), (21, 4, 0);",
        )
        .unwrap();
    db
}

fn file<'a>(snap: &'a SnapshotFiles, path: &str) -> &'a str {
    let (_, bytes) = snap
        .files
        .iter()
        .find(|(p, _)| p == path)
        .unwrap_or_else(|| panic!("missing {path}: {:?}", paths_of(snap)));
    std::str::from_utf8(bytes).unwrap()
}

fn paths_of(snap: &SnapshotFiles) -> Vec<String> {
    snap.files.iter().map(|(p, _)| p.clone()).collect()
}

fn artist_path(name: &str) -> String {
    let s = paths::sanitize_name(name);
    format!("artists/{}/{}.json", paths::bucket_for(&s.to_lowercase()), s)
}

#[test]
fn builds_expected_layout_and_counts() {
    let db = sample_db();
    let snap = build(&db).unwrap();
    assert_eq!(snap.tracks, 5);
    assert_eq!(snap.artists, 3); // Ann, Bob, Various Artists
    assert_eq!(snap.playlists, 3); // フォルダは数えない
    let paths = paths_of(&snap);
    assert!(paths.contains(&"README.md".to_string()));
    assert!(paths.contains(&"index.json".to_string()));
    assert!(paths.contains(&artist_path("Ann")));
    assert!(paths.contains(&artist_path("Various Artists")));
    assert!(paths.contains(&"playlists/Gigs/2026_01 Club.json".to_string()));
    assert!(paths.contains(&"playlists/Warmup.json".to_string()));
    assert!(!paths.iter().any(|p| p.starts_with("playlists/Gigs.json")));

    let index: serde_json::Value = serde_json::from_str(file(&snap, "index.json")).unwrap();
    assert_eq!(index["schema_version"], 1);
    assert_eq!(index["counts"]["tracks"], 5);
    assert_eq!(index["counts"]["albums"], 4); // First, Second, (無題), Hits
    assert_eq!(index["artists"][0]["name"], "Ann");
    assert_eq!(index["artists"][0]["albums"], 2);
    assert_eq!(index["artists"][0]["tracks"], 3);
    assert!(index.get("generated_at").is_none());
    assert_eq!(index["generator"], "crateforge");
    // schema_version の直後に generator。
    let text = file(&snap, "index.json");
    assert!(text.starts_with("{\n  \"schema_version\": 1,\n  \"generator\": \"crateforge\",\n"));
}

#[test]
fn artist_file_content() {
    let db = sample_db();
    let snap = build(&db).unwrap();
    let text = file(&snap, &artist_path("Ann"));
    assert!(text.ends_with("}\n"));
    assert!(text.contains("\n  \"artists\": [")); // 2 スペースインデント
    let v: serde_json::Value = serde_json::from_str(text).unwrap();
    let ann = &v["artists"][0];
    assert_eq!(ann["name"], "Ann");
    let first = &ann["albums"][0];
    assert_eq!(first["title"], "First");
    assert_eq!(first["year"], 2001);
    assert_eq!(first["genre"], "House");
    assert!(first.get("album_artist").is_none());
    let one = &first["tracks"][0];
    assert_eq!(one["persistent_id"], "AAA0000000000001");
    assert!(one.get("artist").is_none()); // グループ名と同じ
    assert!(one.get("genre").is_none()); // アルバム共通
    assert!(one.get("year").is_none());
    assert_eq!(one["disc"], "1/1");
    assert_eq!(one["track"], "1/2");
    assert_eq!(one["bpm"], 120);
    assert_eq!(one["key"], "5A");
    assert_eq!(one["analysis"]["bpm"], 120.0);
    assert_eq!(one["analysis"]["energy"], 0.712);
    assert_eq!(one["analysis"]["loudness_lufs"], -8.46);
    assert_eq!(one["tags"], serde_json::json!(["bridge", "mood:dreamy"]));
    assert!(one.get("missing").is_none());
    let two = &first["tracks"][1];
    assert_eq!(two["key"], "8A"); // 手動上書きが優先
    assert_eq!(two["analysis"]["key"], "9B");
    assert_eq!(two["missing"], true);
    assert!(two.get("rating").is_none());
    assert!(two.get("play_count").is_none());
    assert_eq!(two["comments"], "nice");
    // 2 枚目のアルバム: 別表記のアーティストは曲側に残る。
    let second = &ann["albums"][1];
    assert_eq!(second["title"], "Second");
    assert_eq!(second["tracks"][0]["artist"], "Ann feat. B");
    assert_eq!(second["tracks"][0]["track"], "1");

    let comp: serde_json::Value =
        serde_json::from_str(file(&snap, &artist_path("Various Artists"))).unwrap();
    assert_eq!(comp["artists"][0]["albums"][0]["compilation"], true);
    assert_eq!(comp["artists"][0]["albums"][0]["tracks"][0]["artist"], "X");
}

#[test]
fn no_paths_or_internal_ids_in_output() {
    let db = sample_db();
    let snap = build(&db).unwrap();
    for (path, bytes) in &snap.files {
        let text = std::str::from_utf8(bytes).unwrap();
        assert!(!text.contains("secretuser"), "{path} leaks a file path");
        assert!(!text.contains("location"), "{path}");
        assert!(!text.contains("track_id"), "{path}");
        assert!(!text.contains("vector"), "{path}");
        assert!(!text.contains("peaks"), "{path}");
        assert!(!text.contains("date_modified"), "{path}");
        assert!(!text.contains("search_text"), "{path}");
    }
}

#[test]
fn playlists_include_static_and_smart_members() {
    let db = sample_db();
    let snap = build(&db).unwrap();
    let warm: serde_json::Value =
        serde_json::from_str(file(&snap, "playlists/Warmup.json")).unwrap();
    let p = &warm["playlists"][0];
    assert_eq!(p["name"], "Warmup");
    assert_eq!(p["persistent_id"], "P010");
    assert_eq!(p["tracks"][0]["name"], "Three");
    assert_eq!(p["tracks"][0]["artist"], "Ann feat. B");
    assert_eq!(p["tracks"][1]["persistent_id"], "AAA0000000000001");

    let club: serde_json::Value =
        serde_json::from_str(file(&snap, "playlists/Gigs/2026_01 Club.json")).unwrap();
    assert_eq!(club["playlists"][0]["folder"], serde_json::json!(["Gigs"]));
    assert_eq!(club["playlists"][0]["name"], "2026/01 Club");

    let smart: serde_json::Value =
        serde_json::from_str(file(&snap, "playlists/Housey.json")).unwrap();
    let s = &smart["playlists"][0];
    assert_eq!(s["smart"], true);
    assert_eq!(s["smart_criteria"]["rules"][0]["value"], "House");
    let names: Vec<&str> = s["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(sorted, vec!["One", "Two"]);
}

#[test]
fn colliding_names_share_one_file() {
    let db = Database::open_memory().unwrap();
    // "AC/DC" と "AC:DC" はサニタイズ後に同じ "AC_DC"、"ac_dc" は大文字小文字違い。
    db.conn
        .execute_batch(
            "INSERT INTO tracks (track_id, persistent_id, name, artist, file_exists) VALUES
               (1, 'P1', 'a', 'AC/DC', 1),
               (2, 'P2', 'b', 'AC:DC', 1),
               (3, 'P3', 'c', 'ac_dc', 1),
               (4, 'P4', 'd', 'The Band', 1),
               (5, 'P5', 'e', 'the band', 1),
               (6, 'P6', 'f', 'the band', 1);",
        )
        .unwrap();
    let snap = build(&db).unwrap();
    let artist_files: Vec<_> = paths_of(&snap)
        .into_iter()
        .filter(|p| p.starts_with("artists/"))
        .collect();
    assert_eq!(artist_files.len(), 2, "{artist_files:?}");
    let acdc: serde_json::Value = serde_json::from_str(file(&snap, &artist_path("AC/DC"))).unwrap();
    let names: Vec<&str> = acdc["artists"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["AC/DC", "AC:DC", "ac_dc"]);
    // 大文字小文字違いは同じグループ。表示名は最頻の表記。
    let band: serde_json::Value =
        serde_json::from_str(file(&snap, &artist_path("the band"))).unwrap();
    assert_eq!(band["artists"].as_array().unwrap().len(), 1);
    assert_eq!(band["artists"][0]["name"], "the band");
    assert_eq!(band["artists"][0]["albums"][0]["tracks"].as_array().unwrap().len(), 3);
    assert_eq!(band["artists"][0]["albums"][0]["tracks"][0]["artist"], "The Band");
}

#[test]
fn write_is_idempotent() {
    let db = sample_db();
    let dir = tempfile::tempdir().unwrap();
    let first = export(&db, dir.path(), SnapshotSync::None, false).unwrap();
    assert!(!first.skipped);
    assert!(first.files_written > 0);
    assert_eq!(first.files_deleted, 0);
    let second = export(&db, dir.path(), SnapshotSync::None, false).unwrap();
    assert_eq!(second.files_written, 0);
    assert_eq!(second.files_deleted, 0);
    assert_eq!(second.files_unchanged, first.files_written);
    // 2 回生成したバイト列も同じ。
    assert_eq!(build(&db).unwrap().files, build(&db).unwrap().files);
}

#[test]
fn auto_run_is_throttled() {
    let db = sample_db();
    let dir = tempfile::tempdir().unwrap();
    let first = export(&db, dir.path(), SnapshotSync::None, true).unwrap();
    assert!(!first.skipped);
    let second = export(&db, dir.path(), SnapshotSync::None, true).unwrap();
    assert!(second.skipped);
    // 手動実行はスロットルしない。
    let manual = export(&db, dir.path(), SnapshotSync::None, false).unwrap();
    assert!(!manual.skipped);
    // 31 分前の成功なら自動でも走る。
    let past = chrono::Utc::now().timestamp() - 31 * 60;
    db.set_state(LAST_ATTEMPT_STATE_KEY, &past.to_string()).unwrap();
    assert!(!export(&db, dir.path(), SnapshotSync::None, true).unwrap().skipped);
}

#[test]
fn deletions_are_mirrored_without_touching_other_files() {
    let db = sample_db();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // root 直下のユーザーファイル・.git・管理下の非 JSON は触らない。
    std::fs::write(root.join("NOTES.md"), "mine").unwrap();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::create_dir_all(root.join(".git/artists")).unwrap();
    std::fs::write(root.join(".git/artists/x.json"), "{}").unwrap();
    std::fs::create_dir_all(root.join("artists")).unwrap();
    std::fs::write(root.join("artists/keep.txt"), "x").unwrap();
    // 前回の残骸 (今回は生成しない JSON)。前回の index.json があるので crateforge の出力先とみなされる。
    std::fs::write(
        root.join("index.json"),
        "{\"schema_version\": 1, \"generator\": \"crateforge\"}\n",
    )
    .unwrap();
    std::fs::create_dir_all(root.join("artists/zz/deep")).unwrap();
    std::fs::write(root.join("artists/zz/deep/Old.json"), "{}").unwrap();

    export(&db, root, SnapshotSync::None, false).unwrap();
    assert!(!root.join("artists/zz").exists(), "empty dirs are pruned");
    let bob = root.join(artist_path("Bob"));
    assert!(bob.exists());

    // Bob の曲が消えたら Bob のファイルとバケットのディレクトリも消える。
    db.conn.execute("DELETE FROM tracks WHERE track_id = 4", []).unwrap();
    db.conn.execute("DELETE FROM playlist_tracks WHERE playlist_id = 21", []).unwrap();
    db.conn.execute("DELETE FROM playlists WHERE playlist_id IN (20, 21)", []).unwrap();
    let r = export(&db, root, SnapshotSync::None, false).unwrap();
    assert_eq!(r.files_deleted, 2); // Bob + 2026_01 Club
    assert!(!bob.exists());
    // バケットに他のアーティストがいなければディレクトリごと消える。
    let bucket = bob.parent().unwrap();
    let shared = ["Ann", "Various Artists"]
        .iter()
        .any(|n| root.join(artist_path(n)).parent() == Some(bucket));
    if !shared {
        assert!(!bucket.exists());
    }
    assert!(!root.join("playlists/Gigs").exists());
    assert_eq!(std::fs::read_to_string(root.join("NOTES.md")).unwrap(), "mine");
    assert!(root.join(".git/HEAD").exists());
    assert!(root.join(".git/artists/x.json").exists());
    assert!(root.join("artists/keep.txt").exists());
    assert!(root.join("README.md").exists());
    assert!(root.join("index.json").exists());
}

#[test]
fn case_only_rename_is_rewritten() {
    let db = Database::open_memory().unwrap();
    db.conn
        .execute(
            "INSERT INTO tracks (track_id, persistent_id, name, artist, file_exists) VALUES (1, 'P1', 'a', 'abc', 1)",
            [],
        )
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    export(&db, dir.path(), SnapshotSync::None, false).unwrap();
    db.conn.execute("UPDATE tracks SET artist = 'ABC'", []).unwrap();
    let r = export(&db, dir.path(), SnapshotSync::None, false).unwrap();
    assert_eq!(r.files_deleted, 0);
    let p = dir.path().join(artist_path("ABC"));
    let text = std::fs::read_to_string(&p).unwrap();
    assert!(text.contains("\"name\": \"ABC\""));
    // 古い表記のファイルは残らない (大文字小文字を区別する FS で確認できる)。
    let bucket = p.parent().unwrap();
    let names: Vec<_> = std::fs::read_dir(bucket)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["ABC.json".to_string()]);
    // 次は変更なし。
    let again = export(&db, dir.path(), SnapshotSync::None, false).unwrap();
    assert_eq!(again.files_written, 0);
}

// ---------------------------------------------------------------------------
// git 同期 (git が無い環境では skip)
// ---------------------------------------------------------------------------

fn has_git() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn sh_git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn git_sync_rejects_non_repo() {
    if !has_git() {
        eprintln!("git not found; skipping");
        return;
    }
    let db = sample_db();
    let dir = tempfile::tempdir().unwrap();
    let err = export(&db, dir.path(), SnapshotSync::Git, false).unwrap_err();
    assert!(err.contains("git リポジトリではありません"), "{err}");
    // 何も書き出していない。
    assert!(!dir.path().join("index.json").exists());
}

#[test]
fn git_sync_commits_and_pushes() {
    if !has_git() {
        eprintln!("git not found; skipping");
        return;
    }
    let base = tempfile::tempdir().unwrap();
    let remote = base.path().join("remote.git");
    std::fs::create_dir_all(&remote).unwrap();
    sh_git(&remote, &["init", "-q", "--bare", "-b", "main"]);
    let remote_str = remote.to_string_lossy().to_string();
    sh_git(base.path(), &["clone", "-q", &remote_str, "work"]);
    let work = base.path().join("work");
    sh_git(&work, &["config", "user.name", "Test"]);
    sh_git(&work, &["config", "user.email", "test@example.com"]);
    sh_git(&work, &["config", "commit.gpgsign", "false"]);

    let db = sample_db();
    let r = export(&db, &work, SnapshotSync::Git, false).unwrap();
    let hash = r.committed.clone().expect("committed");
    assert!(r.pushed, "{r:?}");
    assert_eq!(r.visibility, None); // GitHub ではない
    assert_eq!(
        sh_git(&remote, &["log", "-1", "--format=%s", "main"]),
        "snapshot: 5 tracks / 3 artists"
    );
    assert!(sh_git(&remote, &["rev-parse", "main"]).starts_with(&hash));
    assert!(!sh_git(&remote, &["ls-tree", "-r", "--name-only", "main"]).contains("secretuser"));

    // 変更が無ければコミットも push もしない。
    let r2 = export(&db, &work, SnapshotSync::Git, false).unwrap();
    assert_eq!(r2.committed, None);
    assert!(!r2.pushed);

    // 変更があれば 2 つ目のコミット。
    db.conn.execute("UPDATE tracks SET rating = 100 WHERE track_id = 4", []).unwrap();
    let r3 = export(&db, &work, SnapshotSync::Git, false).unwrap();
    assert!(r3.committed.is_some());
    assert!(r3.pushed);
    assert_eq!(sh_git(&remote, &["rev-list", "--count", "main"]), "2");
}

#[test]
fn git_sync_without_upstream_commits_only() {
    if !has_git() {
        eprintln!("git not found; skipping");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path();
    sh_git(work, &["init", "-q", "-b", "main"]);
    sh_git(work, &["config", "user.name", "Test"]);
    sh_git(work, &["config", "user.email", "test@example.com"]);
    sh_git(work, &["config", "commit.gpgsign", "false"]);
    // root がリポジトリのサブフォルダでも動き、外のファイルはコミットしない。
    std::fs::write(work.join("outside.txt"), "x").unwrap();
    let root = work.join("snapshot");
    std::fs::create_dir_all(&root).unwrap();
    let db = sample_db();
    let r = export(&db, &root, SnapshotSync::Git, false).unwrap();
    assert!(r.committed.is_some());
    assert!(!r.pushed);
    let files = sh_git(work, &["ls-tree", "-r", "--name-only", "HEAD"]);
    assert!(files.contains("snapshot/index.json"));
    assert!(!files.contains("outside.txt"));
}

// ---------------------------------------------------------------------------
// 失敗時のスロットル・出力先の安全策
// ---------------------------------------------------------------------------

#[test]
fn auto_failure_is_throttled_too() {
    let db = sample_db();
    let dir = tempfile::tempdir().unwrap();
    // crateforge 以外の index.json があるので失敗する。
    std::fs::write(dir.path().join("index.json"), "{}").unwrap();
    assert!(export(&db, dir.path(), SnapshotSync::None, true).is_err());
    // 30 分以内の自動実行は (失敗した直後でも) スキップされる。
    let again = export(&db, dir.path(), SnapshotSync::None, true).unwrap();
    assert!(again.skipped);
    assert_eq!(db.get_state(LAST_SUCCESS_STATE_KEY).unwrap(), None);
    // 手動はスロットルしない (同じ理由で失敗する)。
    assert!(export(&db, dir.path(), SnapshotSync::None, false).is_err());
}

#[test]
fn rejects_root_with_foreign_index_json() {
    let db = sample_db();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("index.json"), "{\"name\": \"someone else\"}").unwrap();
    std::fs::create_dir_all(root.join("artists")).unwrap();
    std::fs::write(root.join("artists/theirs.json"), "{}").unwrap();
    let err = export(&db, root, SnapshotSync::None, false).unwrap_err();
    assert!(err.contains("crateforge 以外のファイル"), "{err}");
    assert!(root.join("artists/theirs.json").exists());
    assert!(!root.join("README.md").exists());
    // パースできない index.json も拒否。
    std::fs::write(root.join("index.json"), "not json").unwrap();
    assert!(export(&db, root, SnapshotSync::None, false).is_err());
    assert_eq!(std::fs::read_to_string(root.join("index.json")).unwrap(), "not json");
}

#[test]
fn rejects_root_with_json_but_no_index() {
    let db = sample_db();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("playlists/sub")).unwrap();
    std::fs::write(root.join("playlists/sub/mine.json"), "{}").unwrap();
    let err = export(&db, root, SnapshotSync::None, false).unwrap_err();
    assert!(err.contains("crateforge 以外のファイル"), "{err}");
    assert!(root.join("playlists/sub/mine.json").exists());
    assert!(!root.join("index.json").exists());
}

#[test]
fn accepts_fresh_clone_like_root() {
    let db = sample_db();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(root.join("README.md"), "# my backup\n").unwrap();
    std::fs::write(root.join("LICENSE"), "MIT\n").unwrap();
    let r = export(&db, root, SnapshotSync::None, false).unwrap();
    assert!(r.files_written > 0);
    assert!(root.join("index.json").exists());
    assert!(root.join("LICENSE").exists());
    // 2 回目は自分の index.json があるので通る。
    assert_eq!(export(&db, root, SnapshotSync::None, false).unwrap().files_written, 0);
    // 空のフォルダ (存在しないフォルダも) は通る。
    let empty = tempfile::tempdir().unwrap();
    assert!(export(&db, empty.path(), SnapshotSync::None, false).is_ok());
    assert!(export(&db, &empty.path().join("new"), SnapshotSync::None, false).is_ok());
}
