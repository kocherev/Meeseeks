//! Bound the original file and decoded dimensions before accepting an attachment.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{io::Read, path::Path};

pub const MAX_BYTES: usize = 5 * 1024 * 1024;
pub const MAX_ENCODED: usize = MAX_BYTES.div_ceil(3) * 4 + 32;

fn prefix(bytes: &[u8]) -> Result<&'static str> {
    ensure!(bytes.len() <= MAX_BYTES, "Choose an image up to 5 MiB.");
    let prefix = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "data:image/png;base64,"
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        "data:image/jpeg;base64,"
    } else {
        bail!("Choose a PNG or JPEG.");
    };
    let size = imagesize::blob_size(bytes).context("Unreadable image dimensions.")?;
    ensure!(
        (1..=8192).contains(&size.width)
            && (1..=8192).contains(&size.height)
            && size.width * size.height <= 20_000_000,
        "Choose a smaller image."
    );
    Ok(prefix)
}

pub fn read(path: &Path) -> Result<String> {
    let mut bytes = Vec::new();
    ensure!(path.is_file(), "Select a file.");
    std::fs::File::open(path)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    let mut data = prefix(&bytes)?.to_owned();
    STANDARD.encode_string(bytes, &mut data);
    Ok(data)
}

pub fn validate(data: &str) -> Result<()> {
    ensure!(data.len() <= MAX_ENCODED, "Image too large.");
    let (mime, encoded) = data
        .split_once(',')
        .context("Expected an embedded image.")?;
    let bytes = STANDARD.decode(encoded)?;
    ensure!(
        prefix(&bytes)?.trim_end_matches(',') == mime,
        "Image type mismatch."
    );
    Ok(())
}
