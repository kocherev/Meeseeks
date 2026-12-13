//! Offline maintenance. Build with rustc so the server needs no separate Cargo workspace.
use std::env;
use std::fs::{self, File};
use std::io::{Error, ErrorKind, Result};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "../crates/meeseeks/src/state/format.rs"]
mod format;
use format::PROFILE_FORMAT;

fn require(valid: bool, message: &str) -> Result<()> {
    if !valid {
        return Err(Error::other(message));
    }
    Ok(())
}

fn check(command: &mut Command) -> Result<()> {
    let status = command.status()?;
    require(
        status.success(),
        "Operation failed. Do not promote this result.",
    )
}

fn stopped(profile: &Path) -> Result<File> {
    let meta = profile.symlink_metadata()?;
    require(
        meta.is_dir() && meta.mode() & 0o077 == 0,
        "Expected a private profile directory.",
    )?;
    let path = profile.join("core.lock");
    require(
        path.symlink_metadata()?.is_file(),
        "Expected a regular profile lock.",
    )?;
    let lock = File::open(path)?;
    lock.try_lock()
        .map_err(|_| Error::other("Profile in use. Stop Meeseeks before maintenance."))?;
    Ok(lock)
}

fn compatible_profile(profile: &Path) -> Result<()> {
    let marker = profile.join("PROFILE_FORMAT");
    let meta = match marker.symlink_metadata() {
        // First launch and profiles from before the roster have no marker.
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    require(
        meta.is_file()
            && meta.nlink() == 1
            && meta.len() <= 12
            && format::supported(&fs::read(marker)?).is_some(),
        "Unsupported profile format. Use the matching release.",
    )
}

fn restic(source: Option<&Path>) -> Result<Command> {
    let repo = env::var("RESTIC_REPOSITORY").unwrap_or_default();
    require(
        repo.starts_with('/') || repo.contains(':'),
        "Set an absolute or remote RESTIC_REPOSITORY.",
    )?;
    let value = env::var_os("RESTIC_PASSWORD_FILE")
        .ok_or_else(|| Error::other("Set RESTIC_PASSWORD_FILE."))?;
    let path = Path::new(&value);
    let meta = path.symlink_metadata()?;
    require(
        path.is_absolute()
            && meta.is_file()
            && meta.nlink() == 1
            && meta.mode() & 0o077 == 0
            && meta.len() > 0,
        "Use an absolute path to a private, nonempty password file.",
    )?;
    if let Some(source) = source {
        let home = source.canonicalize()?;
        require(
            !path.canonicalize()?.starts_with(&home),
            "Keep the password outside the profile.",
        )?;
        let local = Path::new(repo.strip_prefix("local:").unwrap_or(&repo));
        if local.is_absolute() || repo.starts_with("local:") {
            require(
                local.is_absolute() && !local.canonicalize()?.starts_with(&home),
                "Keep the repository outside the profile.",
            )?;
        }
    }
    let mut command = Command::new("restic");
    command
        .arg("--no-cache")
        .env_remove("RESTIC_PASSWORD")
        .env_remove("RESTIC_PASSWORD_COMMAND")
        .env_remove("RESTIC_REPOSITORY_FILE");
    Ok(command)
}

const CONTENTS: [&str; 5] = [
    "core.db",
    "instructions.md",
    "tls-identity.json",
    "runtime",
    "workspace",
];

const LOGIN_NAMES: [&str; 2] = ["auth.json", ".credentials.json"];

fn validate(profile: &Path, restoring: bool) -> Result<()> {
    compatible_profile(profile)?;
    // Older backups have only the original Chief of Staff workspace.
    match profile.join("agents").symlink_metadata() {
        Ok(meta) => require(
            meta.is_dir() && meta.mode() & 0o077 == 0,
            "Expected private agent workspaces.",
        )?,
        Err(error) if error.kind() == ErrorKind::NotFound => (),
        Err(error) => return Err(error),
    }
    for name in CONTENTS {
        let meta = profile.join(name).symlink_metadata()?;
        let valid = match name {
            "runtime" | "workspace" => meta.is_dir() && meta.mode() & 0o077 == 0,
            "tls-identity.json" => meta.is_file() && meta.len() > 0 && meta.mode() & 0o077 == 0,
            "core.db" => meta.is_file() && meta.len() > 0,
            _ => meta.is_file(),
        };
        require(valid, "Incomplete or unsafe profile.")?;
    }
    for entry in fs::read_dir(profile.join("runtime"))? {
        let entry = entry?;
        if LOGIN_NAMES.iter().any(|name| {
            entry
                .file_name()
                .as_encoded_bytes()
                .starts_with(name.as_bytes())
        }) {
            require(!restoring, "Unexpected login in snapshot.")?;
            // Another path to this file could put the login back in the archive.
            let meta = entry.metadata()?;
            require(
                meta.is_file() && meta.nlink() == 1,
                "Refusing a linked or non-regular login.",
            )?;
        }
    }
    Ok(())
}

fn backup(profile: &Path) -> Result<()> {
    let _lock = stopped(profile)?;
    validate(profile, false)?;
    let mut command = restic(Some(profile))?;
    command
        .current_dir(profile)
        // Resolve the physical working directory even if the caller used a symlink.
        .env_remove("PWD")
        .args(["backup", "--force", "--json", "--tag", "meeseeks"]);
    // Restic matches against full source paths even for relative backup roots.
    // An unanchored pattern also drops matching paths inside the workspace.
    let path = profile.join("runtime").canonicalize()?;
    let mut runtime = String::new();
    for c in path
        .to_str()
        .ok_or_else(|| Error::other("Use a UTF-8 profile path."))?
        .chars()
    {
        if r"\[]*?".contains(c) {
            runtime.push('\\');
        }
        runtime.push(c);
    }
    for name in LOGIN_NAMES {
        command.arg("--exclude").arg(format!("{runtime}/{name}*"));
    }
    for name in ["tmp", "cache"] {
        command.arg("--exclude").arg(format!("{runtime}/{name}"));
    }
    // Include Turso sidecars even when the last process left a write-ahead log.
    for entry in fs::read_dir(profile)? {
        let entry = entry?;
        let name = entry.file_name();
        if name.as_encoded_bytes().starts_with(b"core.db-") {
            require(entry.file_type()?.is_file(), "Unexpected database sidecar.")?;
            command.arg(name);
        } else if name == "agents" || name == "PROFILE_FORMAT" {
            command.arg(name);
        }
    }
    check(command.args(CONTENTS))
}

fn restore(snapshot: &str, fresh: &Path) -> Result<()> {
    require(
        snapshot.len() == 64 && snapshot.bytes().all(|b| b.is_ascii_hexdigit()),
        "Use the full snapshot ID.",
    )?;
    // macOS can retain the current symlink in the executable path.
    let mut bundle = env::current_exe()?.canonicalize()?;
    bundle.pop();
    let worker = verified_worker(&bundle)?;
    let mut command = restic(None)?;
    fs::DirBuilder::new().mode(0o700).create(fresh)?;
    let stage = fresh.join("incoming");
    fs::DirBuilder::new().mode(0o700).create(&stage)?;
    check(
        command
            .args(["restore", snapshot, "--verify", "--quiet", "--target"])
            .arg(&stage),
    )?;
    validate(&stage, true)?;
    // A snapshot may predate a revocation. Never promote stale device access.
    check(
        Command::new(worker)
            .env("MEESEEKS_HOME", &stage)
            .arg("reset-devices"),
    )?;
    fs::rename(stage, fresh.join("profile"))
}

fn trusted_directory(path: &Path, owner: u32) -> Result<()> {
    let meta = path.symlink_metadata()?;
    require(
        meta.is_dir() && meta.uid() == owner && meta.mode() & 0o022 == 0,
        "Untrusted release path.",
    )
}

fn verified_worker(bundle: &Path) -> Result<PathBuf> {
    let owner = env::current_exe()?.metadata()?.uid();
    trusted_directory(bundle, owner)?;
    let artifacts = [
        "meeseeks",
        "codex",
        "codex-code-mode-host",
        "health",
        "maint",
        "meeseeks.service",
        "PROFILE_FORMAT",
    ];
    for name in artifacts.into_iter().chain(["SHA256SUMS"]) {
        let meta = bundle.join(name).symlink_metadata()?;
        require(
            meta.is_file()
                && meta.uid() == owner
                && meta.mode() & 0o022 == 0
                && (matches!(name, "SHA256SUMS" | "meeseeks.service" | "PROFILE_FORMAT")
                    || meta.mode() & 0o111 != 0),
            "Invalid release artifact.",
        )?;
    }
    require(
        format::supported(&fs::read(bundle.join("PROFILE_FORMAT"))?) == Some(PROFILE_FORMAT),
        "Use a release with a compatible profile format.",
    )?;
    let actual = Command::new("sha256sum")
        .current_dir(bundle)
        .args(artifacts)
        .output()?;
    require(
        actual.status.success() && actual.stdout == fs::read(bundle.join("SHA256SUMS"))?,
        "Release checksum mismatch.",
    )?;
    // A fresh manifest cannot tell us if the worker understands linked jobs.
    let worker = bundle.join("meeseeks");
    let reported = Command::new(&worker)
        .env_clear()
        .arg("profile-format")
        .output()?;
    require(
        reported.status.success() && format::supported(&reported.stdout) == Some(PROFILE_FORMAT),
        "The worker does not support this profile format.",
    )?;
    Ok(worker)
}

fn activate(profile: &Path, root: &Path, release: &str) -> Result<()> {
    let _lock = stopped(profile)?;
    compatible_profile(profile)?;
    require(
        !release.is_empty()
            && !release.starts_with('.')
            && release
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
        "Expected a release name.",
    )?;
    let owner = env::current_exe()?.metadata()?.uid();
    trusted_directory(root, owner)?;
    trusted_directory(&root.join("releases"), owner)?;
    let target = Path::new("releases").join(release);
    verified_worker(&root.join(&target))?;
    let current = root.join("current");
    match current.symlink_metadata() {
        Ok(meta) => require(meta.is_symlink(), "Refusing to replace a regular path.")?,
        Err(e) if e.kind() == ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    let next = root.join(format!(".next-{}", std::process::id()));
    symlink(target, &next)?;
    fs::rename(next, current)?;
    File::open(root)?.sync_all()
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["backup", home] => backup(Path::new(home)),
        ["restore", snapshot, new] => restore(snapshot, Path::new(new)),
        ["activate", home, root, version] => activate(Path::new(home), Path::new(root), version),
        _ => Err(Error::other(
            "Expected backup PROFILE, restore SNAPSHOT NEW-DIR, or activate PROFILE PREFIX RELEASE.",
        )),
    }
}
