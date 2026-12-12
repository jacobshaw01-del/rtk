//! Process-level checks on exact reads, local receipts and pipeline selection.
mod common;
use std::{fs, path::Path, process::Command};

fn cli(dir: &Path) -> Command {
    let mut cmd = common::rtk_command();
    cmd.current_dir(dir)
        .env("RTK_RECALL_DB", dir.join("recall.db"))
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir.join(".config"))
        .env("APPDATA", dir);
    cmd
}

fn shown(cmd: &mut Command) -> Vec<u8> {
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{:?}", out);
    out.stdout
}

#[test]
fn same_scope_range_and_full_digest_required() {
    let temp = common::tempdir();
    let dir = temp.path();
    let name = "file's name";
    let data = "distinctive text\r\n".repeat(100);
    let update =
        |suffix: &str| fs::write(dir.join(name), format!("start\n{data}{suffix}")).unwrap();
    update("after");
    let read = |scope: &str, lines: &str| {
        shown(
            cli(dir)
                .env("RTK_READ_SCOPE", scope)
                .args(["read", "--range", lines, "--reuse", name]),
        )
    };
    assert_eq!(read("one", "2:101"), data.as_bytes());
    let notice = String::from_utf8(read("one", "2:101")).unwrap();
    assert!(notice.contains("rtk read --range 2:101 -- ") && notice.len() < data.len());
    assert_eq!(
        shown(
            cli(dir)
                .env("RTK_READ_SCOPE", "one")
                .args(["read", "--range", "2:101", name])
        ),
        data.as_bytes()
    );
    assert_eq!(read("two", "2:101"), data.as_bytes());
    assert!(read("one", "1:101").starts_with(b"start\n"));
    update("later");
    assert_eq!(read("one", "2:101"), data.as_bytes());
    let db = rusqlite::Connection::open(dir.join("recall.db")).unwrap();
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM read_receipts WHERE length(digest)=32 AND length(scope_key)=32",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 3);
    db.execute_batch("UPDATE read_receipts SET shown_at = shown_at - 601")
        .unwrap();
    assert_eq!(read("one", "2:101"), data.as_bytes());
    fs::write(
        dir.join(name),
        format!("start\n{}", data.replace("text", "edit")),
    )
    .unwrap();
    assert_eq!(
        read("one", "2:101"),
        data.replace("text", "edit").as_bytes()
    );
}

#[test]
fn no_session_disabled_missing_store_and_binary_stay_exact() {
    let temp = common::tempdir();
    let d = temp.path();
    let data = vec![b'a'; 1400];
    fs::write(d.join("data"), &data).unwrap();
    let cmd = || {
        let mut c = cli(d);
        c.args(["read", "--reuse", "data"]);
        c
    };
    for _ in 0..2 {
        assert_eq!(shown(&mut cmd()), data);
        assert_eq!(
            shown(cmd().env("CODEX_THREAD_ID", "id").env("RTK_RECALL", "0")),
            data
        );
        assert_eq!(
            shown(
                cmd()
                    .env("CODEX_THREAD_ID", "id")
                    .env("RTK_RECALL_DB", d.join("data").join("missing.db"))
            ),
            data
        );
    }
    assert!(!d.join("recall.db").exists());
    for b in [0, 255] {
        fs::write(d.join("data"), vec![b; 1400]).unwrap();
        for _ in 0..2 {
            assert_eq!(shown(cmd().env("CODEX_THREAD_ID", "id")), vec![b; 1400]);
        }
    }
    for args in [
        &["--range", "0:2", "data"][..],
        &["--reuse", "data", "data"],
        &["--reuse", "-"],
        &["--reuse", "-n", "data"],
        &["--range", "1:2", "."],
    ] {
        assert!(
            !cli(d)
                .arg("read")
                .args(args)
                .output()
                .unwrap()
                .status
                .success(),
            "{args:?}"
        );
    }
}

#[test]
fn configurable_profile_and_pipeline_are_opt_in() {
    let temp = common::tempdir();
    let d = temp.path();
    let cfg = d.join(if cfg!(target_os = "macos") {
        "Library/Application Support/rtk"
    } else if cfg!(windows) {
        "rtk"
    } else {
        ".config/rtk"
    });
    fs::create_dir_all(&cfg).unwrap();
    let path = cfg.join("config.toml");
    fs::write(&path, "[limits]\ngrep_max_results=123\n").unwrap();
    let partial: serde_json::Value =
        serde_json::from_slice(&shown(cli(d).args(["config", "profile"]))).unwrap();
    assert_eq!(partial["grep_max_results"], 123);
    assert_eq!(partial["grep_max_per_file"], 25);
    fs::write(&path, "[limits]\ngrep_max_results='invalid'\n").unwrap();
    assert!(
        !cli(d)
            .args(["config", "profile"])
            .output()
            .unwrap()
            .status
            .success()
    );
    fs::write(d.join("uncached"), vec![b'x'; 1400]).unwrap();
    for _ in 0..2 {
        assert_eq!(
            shown(
                cli(d)
                    .env("RTK_READ_SCOPE", "scope")
                    .args(["read", "--reuse", "uncached"])
            )
            .len(),
            1400
        );
    }
    assert!(!d.join("recall.db").exists());
    fs::write(&path, "").unwrap();
    let pipeline = "rtk rg -n term file | tail -1";
    let before = cli(d).args(["rewrite", pipeline]).output().unwrap();
    assert!(!before.stdout.starts_with(b"rtk run rg"));
    fs::write(cfg.join("config.toml"),"[agent]\nexact_pipelines=true\nuse_codex_default=true\n[agent.models.example]\ngrep_max_results=123\nreuse_min_bytes=512\n").unwrap();
    fs::create_dir_all(d.join("codex")).unwrap();
    fs::write(d.join("codex/config.toml"), "model='example'\n").unwrap();
    let profile = |env: &[(&str, &str)]| -> serde_json::Value {
        serde_json::from_slice(&shown(
            cli(d)
                .env("CODEX_HOME", d.join("codex"))
                .envs(env.iter().copied())
                .args(["config", "profile"]),
        ))
        .unwrap()
    };
    assert_eq!(profile(&[])["matched"], false);
    let p = profile(&[("CODEX_THREAD_ID", "id")]);
    assert_eq!(p["source"], "codex-config-default");
    assert_eq!(p["grep_max_results"], 123);
    assert_eq!(
        profile(&[("CODEX_MODEL", "other"), ("CODEX_THREAD_ID", "id")])["matched"],
        false
    );
    fs::write(d.join("sample"), vec![b'x'; 600]).unwrap();
    for n in [600, 0] {
        let result = shown(
            cli(d)
                .env("RTK_MODEL", "example")
                .env("RTK_READ_SCOPE", "scope")
                .args(["read", "--reuse", "sample"]),
        );
        assert_eq!(result.len() == 600, n == 600);
    }
    let after = cli(d).args(["rewrite", pipeline]).output().unwrap();
    assert_eq!(after.status.code(), Some(3));
    assert_eq!(after.stdout, b"rtk run rg -n term file | tail -1");
}
