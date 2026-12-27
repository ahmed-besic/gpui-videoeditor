//! `gve update`, the update `gve new` starts with, and the notice other commands print.
//!
//! A new version can change how a video looks, so only `gve new` updates by itself: there's no
//! video yet. Downloads go through `curl` and `tar`, which every supported OS has or packages.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use anyhow::{Context as _, Result, ensure};
use sha2::{Digest as _, Sha256};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES: &str = "https://github.com/ahmed-besic/gpui-videoeditor/releases";
/// This build's platform in release file names. Only the release workflow sets it: a gve built
/// from source never updates.
const TARGET: Option<&str> = option_env!("GVE_RELEASE_TARGET");
const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// Installs the newest release over this binary, if it's newer. Returns the version installed now.
pub fn update() -> Result<String> {
    let target = TARGET.context(
        "this gve was built from source: update it with git pull and cargo build --release",
    )?;
    let latest = latest()?;
    if !is_newer(&latest, CURRENT) {
        return Ok(CURRENT.into());
    }
    install_over(&this_exe()?, target, &latest)?;
    Ok(latest)
}

/// For `gve new`: if there's a newer release, installs it, runs this command on it and exits.
/// Returns to go on with this version: it's the newest, updates are off, or updating failed.
pub fn update_and_rerun() {
    let Some(target) = TARGET.filter(|_| !is_off()) else {
        return;
    };
    // No answer means offline, usually: `gve new` works without a network.
    let Some(latest) = latest().ok().filter(|latest| is_newer(latest, CURRENT)) else {
        return;
    };
    // The path comes first: once replaced, Linux reports this process's file as deleted.
    let rerun = this_exe().and_then(|exe| {
        install_over(&exe, target, &latest)?;
        Ok(Command::new(exe)
            .args(env::args_os().skip(1))
            .env("GVE_NO_UPDATE", "1")
            .status()?)
    });
    match rerun {
        Ok(status) => std::process::exit(status.code().unwrap_or(1)),
        Err(e) => eprintln!("couldn't update gve, going on with {CURRENT}: {e:#}"),
    }
}

fn install_over(exe: &Path, target: &str, version: &str) -> Result<()> {
    eprintln!("updating gve {CURRENT} to {version}…");
    install(exe, &format!("{RELEASES}/download"), target, version)
}

/// Says when there's a newer release, at most once a day, and never waits for the network: a
/// check runs on after this process, and leaves what it found for the next command.
pub fn notice() {
    if TARGET.is_none() || is_off() {
        return;
    }
    // What the last check found, or nothing once that was said. Its age says when the next is due.
    let Some(found) = cache_dir().map(|dir| dir.join("gve/update-check")) else {
        return;
    };
    let latest = fs::read_to_string(&found)
        .ok()
        .and_then(|url| parse_latest(&url).ok());
    if let Some(latest) = latest.filter(|latest| is_newer(latest, CURRENT)) {
        // If it can't be cleared, every command would repeat this.
        if fs::write(&found, "").is_ok() {
            eprintln!("gve {latest} is out (this is {CURRENT}): run gve update");
        }
        return;
    }
    let checked = fs::metadata(&found).and_then(|file| file.modified()).ok();
    if checked.is_some_and(|at| at.elapsed().is_ok_and(|age| age < CHECK_EVERY)) {
        return;
    }
    let file = found
        .parent()
        .and_then(|dir| fs::create_dir_all(dir).ok())
        .and_then(|()| fs::File::create(&found).ok());
    if let Some(file) = file {
        let _ = curl_latest()
            .stdin(Stdio::null())
            .stdout(file)
            .stderr(Stdio::null())
            .spawn();
    }
}

fn is_off() -> bool {
    env::var_os("GVE_NO_UPDATE").is_some()
}

fn this_exe() -> Result<PathBuf> {
    let exe = env::current_exe().context("finding gve's own file")?;
    // Replace the file, not a symlink to it. (Windows' `\\?\` paths confuse other programs.)
    Ok(match cfg!(windows) {
        true => exe,
        false => exe.canonicalize()?,
    })
}

fn cache_dir() -> Option<PathBuf> {
    let dir = |name| {
        env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if cfg!(windows) {
        dir("LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        Some(dir("HOME")?.join("Library/Caches"))
    } else {
        dir("XDG_CACHE_HOME").or_else(|| Some(dir("HOME")?.join(".cache")))
    }
}

fn latest() -> Result<String> {
    let url = run(&mut curl_latest()).context("checking for a new gve")?;
    parse_latest(&url)
}

/// Prints where `releases/latest` redirects: `…/releases/tag/v1.2.3`. Unlike GitHub's API, it has
/// no hourly limit.
fn curl_latest() -> Command {
    let mut curl = Command::new("curl");
    curl.args(["-fsSLI", "--max-time", "5", "-w", "%{url_effective}", "-o"])
        .arg(if cfg!(windows) { "NUL" } else { "/dev/null" })
        .arg(format!("{RELEASES}/latest"));
    curl
}

fn parse_latest(url: &str) -> Result<String> {
    url.rsplit_once("/tag/v")
        .map(|(_, version)| version.trim())
        .filter(|version| parts(version).is_some())
        .map(str::to_owned)
        .with_context(|| format!("no released version in '{url}'"))
}

fn parts(version: &str) -> Option<[u64; 3]> {
    let parts: Option<Vec<u64>> = version.split('.').map(|n| n.parse().ok()).collect();
    parts?.try_into().ok()
}

fn is_newer(version: &str, than: &str) -> bool {
    parts(version) > parts(than)
}

/// Downloads `version`'s package from `downloads`, checks it and puts its gve in `exe`'s place.
/// If anything fails, `exe` stays as it was.
fn install(exe: &Path, downloads: &str, target: &str, version: &str) -> Result<()> {
    // Beside `exe`, so the swap is a rename on one disk.
    let dir = exe.with_file_name(format!(".gve-update-{}", std::process::id()));
    fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let result = download(&dir, downloads, target, version).and_then(|new| swap(&new, exe));
    let _ = fs::remove_dir_all(&dir);
    result
}

/// The new binary in `dir`: its package matches the published checksum, and it starts.
fn download(dir: &Path, downloads: &str, target: &str, version: &str) -> Result<PathBuf> {
    let package = format!("gve-v{version}-{target}");
    let extension = if cfg!(windows) { "zip" } else { "tar.gz" };
    let archive = format!("{package}.{extension}");
    let checksum = format!("{archive}.sha256");
    for file in [&archive, &checksum] {
        // Gives up when stalled, not when slow.
        run(Command::new("curl")
            .args(["-fsSL", "--connect-timeout", "10"])
            .args(["--speed-limit", "1000", "--speed-time", "15", "-o", file])
            .arg(format!("{downloads}/v{version}/{file}"))
            .current_dir(dir))
        .with_context(|| format!("downloading {file}"))?;
    }

    let published = fs::read_to_string(dir.join(&checksum))?;
    let actual: String = Sha256::digest(fs::read(dir.join(&archive))?)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    ensure!(
        published.split_whitespace().next() == Some(&actual),
        "{archive} doesn't match its published checksum"
    );

    // Windows' tar reads zip files too.
    run(Command::new("tar").args(["-xf", &archive]).current_dir(dir))
        .with_context(|| format!("unpacking {archive}"))?;
    let new = dir
        .join(package)
        .join(format!("gve{}", env::consts::EXE_SUFFIX));
    let reported = run(Command::new(&new).arg("--version")).context("trying the new gve")?;
    ensure!(
        reported.trim() == format!("gve {version}"),
        "the new gve says it's '{}', not {version}",
        reported.trim()
    );
    Ok(new)
}

fn swap(new: &Path, exe: &Path) -> Result<()> {
    let context = || format!("replacing {}", exe.display());
    if cfg!(windows) {
        // A running .exe can't be replaced, only renamed. The next update replaces the old one.
        let old = exe.with_extension("old.exe");
        fs::rename(exe, &old).with_context(context)?;
        return fs::rename(new, exe)
            .inspect_err(|_| {
                let _ = fs::rename(&old, exe);
            })
            .with_context(context);
    }
    fs::rename(new, exe).with_context(context)
}

/// Runs `command` to its end; returns its stdout, or its stderr as the error.
fn run(command: &mut Command) -> Result<String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let output = command
        .output()
        .with_context(|| format!("running {name} (is it installed?)"))?;
    ensure!(
        output.status.success(),
        "{name} failed ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_latest_version_and_compares_it_by_number() {
        let latest = parse_latest(&format!("{RELEASES}/tag/v0.10.0")).unwrap();
        assert!(is_newer(&latest, "0.9.9"));
        assert!(!is_newer(&latest, "0.10.0"));
        assert!(!is_newer(&latest, "1.0.0"));
        // No release yet: GitHub stays on the list.
        assert!(parse_latest(RELEASES).is_err());
    }

    /// Releases in a folder, whose `gve` is a script that prints `reports`.
    #[cfg(unix)]
    fn install_from_folder(name: &str, reports: &str, corrupt: bool) -> (Result<()>, String) {
        use std::os::unix::fs::PermissionsExt as _;

        let root = env::temp_dir().join(format!("gve-update-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (release, bin) = (root.join("v9.0.0"), root.join("bin"));
        let package = release.join("gve-v9.0.0-test");
        fs::create_dir_all(&package).unwrap();
        fs::create_dir_all(&bin).unwrap();
        let new = package.join("gve");
        fs::write(&new, format!("#!/bin/sh\necho '{reports}'\n")).unwrap();
        fs::set_permissions(&new, fs::Permissions::from_mode(0o755)).unwrap();
        let archive = "gve-v9.0.0-test.tar.gz";
        run(Command::new("tar")
            .args(["-czf", archive, "gve-v9.0.0-test"])
            .current_dir(&release))
        .unwrap();
        let bytes = fs::read(release.join(archive)).unwrap();
        let hash: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        fs::write(
            release.join(format!("{archive}.sha256")),
            format!("{hash}  {archive}\n"),
        )
        .unwrap();
        if corrupt {
            fs::write(release.join(archive), &bytes[..bytes.len() - 1]).unwrap();
        }

        let exe = bin.join("gve");
        fs::write(&exe, "old").unwrap();
        let result = install(&exe, &format!("file://{}", root.display()), "test", "9.0.0");
        let installed = fs::read_to_string(&exe).unwrap();
        assert_eq!(fs::read_dir(&bin).unwrap().count(), 1, "leftover files");
        fs::remove_dir_all(&root).unwrap();
        (result, installed)
    }

    #[cfg(unix)]
    #[test]
    fn installs_a_release_or_leaves_the_old_one() {
        let (result, installed) = install_from_folder("good", "gve 9.0.0", false);
        result.unwrap();
        assert!(installed.contains("gve 9.0.0"));

        for (name, reports, corrupt, error) in [
            ("corrupt", "gve 9.0.0", true, "checksum"),
            ("wrong", "gve 8.0.0", false, "not 9.0.0"),
        ] {
            let (result, installed) = install_from_folder(name, reports, corrupt);
            let message = format!("{:#}", result.unwrap_err());
            assert!(message.contains(error), "{name}: {message}");
            assert_eq!(installed, "old", "{name}");
        }
    }
}
