use anyhow::{Context, Result, ensure};
use meeseeks_computer::{Files, MAX_FILE_BYTES, MAX_FILES, valid_name, validate_files};
use std::{
    fs::{self, Metadata, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

pub fn seed(root: &Path, files: &Files) -> Result<()> {
    validate_files(files)?;
    for (name, body) in files {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(root.join(name))?
            .write_all(body.as_bytes())?;
    }
    Ok(())
}

/// Called only after the workload and all of its descendants have exited.
pub fn snapshot(root: &Path) -> Result<Files> {
    let dev = fs::metadata(root)?.dev();
    let mut files = Files::new();
    for item in fs::read_dir(root)? {
        let item = item?;
        let name = item
            .file_name()
            .into_string()
            .ok()
            .context("Invalid output name.")?;
        ensure!(
            files.len() < MAX_FILES && valid_name(&name),
            "Unexpected workspace entry."
        );
        let meta = item.metadata()?;
        ensure!(meta.dev() == dev, "Unexpected workspace mount.");
        let contents = read_file(&item.path(), &meta)?;
        ensure!(
            files.insert(name, contents).is_none(),
            "Replaced workspace entry."
        );
    }
    validate_files(&files)?;
    Ok(files)
}

fn read_file(path: &Path, before: &Metadata) -> Result<String> {
    ensure!(
        before.is_file() && before.nlink() == 1 && before.len() <= MAX_FILE_BYTES as u64,
        "Expected one regular text file."
    );
    // A pathname check alone does not protect the open. Refuse links and never
    // block on a pipe that replaced a regular file between these two calls.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)?;
    let same = |meta: Metadata| {
        meta.is_file()
            && meta.nlink() == 1
            && meta.dev() == before.dev()
            && meta.ino() == before.ino()
            && meta.len() == before.len()
            && meta.ctime() == before.ctime()
            && meta.ctime_nsec() == before.ctime_nsec()
    };
    ensure!(same(file.metadata()?), "Replaced workspace file.");
    let mut body = String::new();
    (&file)
        .take(MAX_FILE_BYTES as u64 + 1)
        .read_to_string(&mut body)?;
    ensure!(
        body.len() as u64 == before.len()
            && same(file.metadata()?)
            && same(fs::symlink_metadata(path)?),
        "Changed workspace file."
    );
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn input_is_exclusive_and_output_is_a_complete_snapshot() -> Result<()> {
        let home = tempfile::tempdir()?;
        let root = home.path();
        let input = Files::from([("first".into(), "1".into()), ("second".into(), "2".into())]);
        seed(root, &input)?;
        assert_eq!(snapshot(root)?, input);
        assert!(seed(root, &Files::from([("first".into(), "replace".into())])).is_err());
        assert_eq!(snapshot(root)?, input);
        fs::rename(root.join("first"), root.join("renamed"))?;
        fs::write(root.join("second"), "☕")?;
        let saved = snapshot(root)?;
        assert_eq!(saved["second"], "☕");
        assert_eq!(saved["renamed"], "1");
        assert!(!saved.contains_key("first"));
        Ok(())
    }

    #[test]
    fn links_even_to_other_regular_workspace_files_and_nonfiles_are_refused() -> Result<()> {
        let home = tempfile::tempdir()?;
        let root = home.path();
        let first = root.join("real");
        let other = root.join("other");
        fs::write(&first, "text")?;
        symlink(&first, &other)?;
        assert!(snapshot(root).is_err());
        fs::remove_file(&other)?;
        fs::hard_link(&first, &other)?;
        assert!(snapshot(root).is_err());
        fs::remove_file(&other)?;
        fs::create_dir(&other)?;
        assert!(snapshot(root).is_err());
        Ok(())
    }

    #[test]
    fn swapped_changed_binary_and_oversize_outputs_are_rejected() -> Result<()> {
        let home = tempfile::tempdir()?;
        let root = home.path();
        let file = root.join("item");
        fs::write(&file, "original")?;
        let saved = fs::symlink_metadata(&file)?;
        fs::rename(&file, root.join("prior"))?;
        fs::write(&file, "replaced")?;
        assert!(read_file(&file, &saved).is_err());
        let saved = fs::symlink_metadata(&file)?;
        fs::write(&file, "changed")?;
        assert!(read_file(&file, &saved).is_err());
        for data in [vec![0], vec![0xff], vec![b'a'; MAX_FILE_BYTES + 1]] {
            fs::write(&file, data)?;
            assert!(snapshot(root).is_err());
        }
        Ok(())
    }
}
