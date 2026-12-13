//! One bounded JSON line each way. The socket stays open until the reply.
use anyhow::{Result, ensure};
use serde::{Deserialize, Deserializer, Serialize, de};
use std::{collections::BTreeMap, fmt};

pub const SOCKET: &str = "/run/meeseeks-computer/worker.sock";
pub const VERSION: u8 = 1;
pub const MAX_SCRIPT_BYTES: usize = 4096;
pub const MAX_OUTPUT_BYTES: usize = 4096;
pub const MAX_FILES: usize = 16;
pub const MAX_NAME_BYTES: usize = 64;
pub const MAX_FILE_BYTES: usize = 8192;
pub const MAX_TOTAL_BYTES: usize = 32768;
// Even the longest valid reply fits when a byte needs six JSON escape bytes.
pub const MAX_FRAME_BYTES: usize = 256 * 1024;

pub type Files = BTreeMap<String, String>;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub version: u8,
    pub script: String,
    #[serde(deserialize_with = "read_files")]
    pub files: Files,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Response {
    pub version: u8,
    pub status: u8,
    pub stdout: String,
    pub stderr: String,
    /// A complete replacement on success. A failed run never commits files.
    #[serde(deserialize_with = "read_files")]
    pub files: Files,
}

pub fn valid_name(name: &str) -> bool {
    name.len() <= MAX_NAME_BYTES
        && name
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

pub fn validate_files(files: &Files) -> Result<()> {
    ensure!(files.len() <= MAX_FILES, "Too many workspace files.");
    let mut total = 0;
    for (name, text) in files {
        ensure!(valid_name(name), "Invalid workspace file name.");
        ensure!(
            text.len() <= MAX_FILE_BYTES && !text.contains('\0'),
            "Invalid or oversized workspace file."
        );
        total += text.len();
    }
    ensure!(total <= MAX_TOTAL_BYTES, "Workspace is too large.");
    Ok(())
}

// Normal map deserialization silently replaces an earlier file of the same name.
fn read_files<'de, D: Deserializer<'de>>(input: D) -> Result<Files, D::Error> {
    struct FileMap;
    impl<'de> de::Visitor<'de> for FileMap {
        type Value = Files;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a map of file names to text")
        }
        fn visit_map<M: de::MapAccess<'de>>(self, mut map: M) -> Result<Files, M::Error> {
            let mut files = Files::new();
            while let Some((name, text)) = map.next_entry()? {
                if files.len() >= MAX_FILES || files.insert(name, text).is_some() {
                    return Err(de::Error::custom("Duplicate or excess workspace file."));
                }
            }
            Ok(files)
        }
    }
    input.deserialize_map(FileMap)
}

fn encode(value: &impl Serialize) -> Result<Vec<u8>> {
    let mut frame = serde_json::to_vec(value)?;
    frame.push(b'\n');
    ensure!(frame.len() <= MAX_FRAME_BYTES, "Worker frame too large.");
    Ok(frame)
}

fn decode<T: de::DeserializeOwned>(frame: &[u8]) -> Result<T> {
    ensure!(
        frame.len() <= MAX_FRAME_BYTES && frame.ends_with(b"\n"),
        "Missing or oversized worker frame."
    );
    let body = &frame[..frame.len() - 1];
    ensure!(
        !body.iter().any(|&b| matches!(b, b'\r' | b'\n')),
        "Expected one worker frame."
    );
    serde_json::from_slice(body).map_err(|_| anyhow::anyhow!("Invalid worker message."))
}

impl Request {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.version == VERSION, "Unsupported worker version.");
        ensure!(
            self.script.len() <= MAX_SCRIPT_BYTES
                && !self.script.trim().is_empty()
                && !self.script.contains('\0'),
            "Invalid or oversized script."
        );
        validate_files(&self.files)
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        self.validate()?;
        encode(self)
    }

    pub fn decode(frame: &[u8]) -> Result<Self> {
        let request: Self = decode(frame)?;
        request.validate()?;
        Ok(request)
    }
}

impl Response {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.version == VERSION, "Unsupported worker version.");
        ensure!(
            self.status == 0 || self.files.is_empty(),
            "A failed run cannot return files."
        );
        for output in [&self.stdout, &self.stderr] {
            ensure!(
                output.len() <= MAX_OUTPUT_BYTES && !output.contains('\0'),
                "Invalid or oversized output."
            );
        }
        validate_files(&self.files)
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        self.validate()?;
        encode(self)
    }

    pub fn decode(frame: &[u8]) -> Result<Self> {
        let response: Self = decode(frame)?;
        response.validate()?;
        Ok(response)
    }
}
