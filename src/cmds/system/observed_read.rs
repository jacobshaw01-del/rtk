//! Opt-in, session-scoped reads. Receipts contain hashes, never file contents.
use crate::core::{
    agent, config, pipeline_config, retriever, shell::quote_word, tracking, user_dirs, user_env,
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

fn bounds(range: &str) -> Result<(usize, usize)> {
    let (a, b) = range
        .split_once(':')
        .context("expected a 1-based START:END range")?;
    let first = a.parse::<usize>().context("invalid first line")?;
    let last = b.parse::<usize>().context("invalid last line")?;
    ensure!(first > 0 && first <= last, "expected 1 <= START <= END");
    Ok((first, last))
}

// Hash and select from the same stream. A plain range stops at its last
// newline. With reuse, even a change outside the selected region matters.
fn read_window(
    mut input: impl io::Read,
    first: usize,
    last: usize,
    hash: bool,
) -> io::Result<(Vec<u8>, Option<[u8; 32]>)> {
    let mut digest = hash.then(Sha256::new);
    let mut output = Vec::new();
    let mut line = 1;
    let mut buf = [0u8; 32768];
    loop {
        let n = match input.read(&mut buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if n == 0 {
            break;
        }
        if let Some(h) = &mut digest {
            h.update(&buf[..n]);
        }
        if line > last {
            continue;
        }
        for piece in buf[..n].split_inclusive(|&c| c == b'\n') {
            if line >= first {
                output.extend_from_slice(piece);
            }
            if piece.ends_with(b"\n") {
                line += 1;
                if line > last {
                    if !hash {
                        return Ok((output, None));
                    }
                    break;
                }
            }
        }
    }
    Ok((output, digest.map(|h| h.finalize().into())))
}

fn session() -> Option<(&'static str, String)> {
    for key in [
        "RTK_READ_SCOPE",
        "CODEX_THREAD_ID",
        "CODEX_SESSION_ID",
        "CLAUDE_CODE_SESSION_ID",
    ] {
        if let Some(value) = user_env::var(key).filter(|v| !v.trim().is_empty()) {
            return Some((key, value));
        }
    }
    None
}

struct Receipt {
    key: [u8; 32],
    digest: [u8; 32],
    hint: String,
}

fn receipt(
    file: &Path,
    digest: [u8; 32],
    config: &config::Config,
    range: Option<(usize, usize)>,
    output: &str,
) -> Option<Receipt> {
    let (scope, id) = session()?;
    let path = file.to_str()?;
    if path.chars().any(char::is_control) || !(256..=12_000).contains(&output.len()) {
        return None;
    }
    let profile = agent::resolve(config);
    if output.len() < profile.reuse_min_bytes {
        return None;
    }
    let cwd = user_dirs::current_dir().ok()?;
    let canonical = file.canonicalize().ok()?;
    let range_arg = range
        .map(|(a, b)| format!("--range {a}:{b} "))
        .unwrap_or_default();
    let hint = format!(
        "[matches a recent read in this session, {} bytes. Read again with rtk read {range_arg}-- {}]\n",
        output.len(),
        quote_word(path)
    );
    if hint.len() >= output.len() {
        return None;
    }
    let mut key = Sha256::new();
    for part in [
        scope,
        id.as_str(),
        cwd.to_str()?,
        canonical.to_str()?,
        range_arg.as_str(),
    ] {
        key.update(part.as_bytes());
        key.update([0]);
    }
    Some(Receipt {
        key: key.finalize().into(),
        digest,
        hint,
    })
}

pub fn run(file: &Path, range: Option<&str>, reuse: bool) -> Result<()> {
    let timer = tracking::TimedExecution::start();
    let range = range.map(bounds).transpose()?;
    if let Some(decision) = pipeline_config::before_read_decision(file, range.is_none()) {
        anyhow::bail!("{}", decision.message);
    }
    ensure!(file.is_file(), "range and reuse require a regular file");
    let handle = fs::File::open(file).with_context(|| format!("open {}", file.display()))?;
    ensure!(
        handle.metadata()?.is_file(),
        "range and reuse require a regular file"
    );
    // Never replace an unreadable config with defaults that enable writes.
    let cfg = if reuse && !retriever::recovery_disabled_by_env() && session().is_some() {
        config::Config::load()
            .ok()
            .filter(|c| c.retriever.mode == retriever::RecoveryMode::Sqlite)
    } else {
        None
    };
    let hash = cfg.is_some();
    let (first, last) = range.unwrap_or((1, usize::MAX));
    let (bytes, digest) = read_window(handle, first, last, hash)?;
    let selected = bytes.as_slice();
    let record = digest.filter(|_| !selected.contains(&0)).and_then(|hash| {
        std::str::from_utf8(selected)
            .ok()
            .and_then(|text| receipt(file, hash, cfg.as_ref()?, range, text))
    });
    let hit = record.as_ref().filter(|r| {
        cfg.as_ref()
            .is_some_and(|c| retriever::seen_read(&c.retriever, &r.key, &r.digest))
    });
    let shown = hit.map_or(selected, |r| r.hint.as_bytes());
    {
        let mut out = io::stdout().lock();
        out.write_all(shown)?;
        out.flush()?;
    }
    // Never mark a broken pipe, failed read or the reminder itself as a fresh read.
    if hit.is_none()
        && let (Some(r), Some(cfg)) = (&record, &cfg)
    {
        retriever::remember_read(&cfg.retriever, &r.key, &r.digest);
    }
    timer.track(
        &super::read::cat_label(file),
        "rtk read",
        &String::from_utf8_lossy(selected),
        &String::from_utf8_lossy(shown),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn window(data: &[u8], a: usize, b: usize) -> Vec<u8> {
        let (bytes, digest) = read_window(data, a, b, true).unwrap();
        assert_eq!(digest.unwrap().as_slice(), &Sha256::digest(data)[..]);
        assert_eq!(read_window(data, a, b, false).unwrap().0, bytes);
        bytes
    }
    #[test]
    fn ranges_are_inclusive_and_byte_exact() {
        assert_eq!(window(b"a\r\nb\r\nc", 2, 2), b"b\r\n");
        assert_eq!(window(b"a\nb\nc", 2, 80), b"b\nc");
        assert_eq!(window(b"a\n", 2, 5), b"");
        assert_eq!(window(b"a", 3, 5), b"");
        assert_eq!(window(b"\xff\n\n", 1, 1), b"\xff\n");
        let large = format!("{}\nx\n{}", "a".repeat(65535), "y".repeat(65536));
        assert_eq!(window(large.as_bytes(), 2, 2), b"x\n");
        for range in ["0:1", "3:2", "3:", "3", "a:b"] {
            assert!(bounds(range).is_err());
        }
    }
}
