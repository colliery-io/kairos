//! `kairos images` (KAIROS-T-0827, COLLIERY-I-0730, KAIROS-A-0091): the
//! images that the content of an item shows.
//!
//! `upload <FILE>` sends an image file to the deployment
//! (`POST /api/images`) and prints the markdown that shows it:
//! `![name](/images/<id>)`. The caller writes that line into the content of
//! a task, a document or an ADR. An image that no content names is deleted
//! after 3 days.
//!
//! [`read_image_file`] is also the read of the MCP tool `upload_image` of
//! `kairos mcp-proxy` ([`super::mcp_proxy`]): an agent gives a path, and no
//! bytes go through the model.

use std::io::Read as _;
use std::path::Path;

use kairos_client::types_images::MAX_IMAGE_BYTES;
use serde_json::json;

use crate::context::{Common, client, print_json};
use crate::error::CliError;

/// Images of item content.
#[derive(clap::Subcommand, Debug)]
pub enum ImagesCommand {
    /// Upload an image file (png, jpeg, gif or webp, 512 KB at most) and
    /// print the markdown that shows it. Write the markdown into the
    /// content of a task, a document or an ADR
    Upload {
        /// The path of the image file
        #[arg(value_name = "FILE")]
        file: std::path::PathBuf,
        /// The name for the alt text of the markdown (default: the name of
        /// the file)
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
        #[command(flatten)]
        common: Common,
    },
}

impl ImagesCommand {
    pub async fn run(self) -> Result<(), CliError> {
        match self {
            ImagesCommand::Upload { file, name, common } => {
                let (file_name, bytes) = read_image_file(&file)?;
                let client = client(&common)?;
                let name = name.unwrap_or(file_name);
                let image = client.upload_image(Some(&name), bytes).await?;
                if common.json {
                    return print_json(&image);
                }
                println!("{}", image.markdown);
                Ok(())
            }
        }
    }
}

/// A refusal of the path of an image file, with the field `path` in its
/// details.
fn path_refused(code: &str, text: String) -> CliError {
    CliError::Coded {
        auth: false,
        code: code.to_string(),
        text,
        details: json!({ "field": "path" }),
    }
}

/// The refusal of a file over the limit: the code and the limit of the
/// server (`IMAGE_TOO_LARGE`, `max_bytes`), and the path.
fn too_large(shown: &dyn std::fmt::Display) -> CliError {
    CliError::Coded {
        auth: false,
        code: "IMAGE_TOO_LARGE".to_string(),
        text: format!(
            "The file {shown} is larger than 512 KB. Kairos takes an image of {MAX_IMAGE_BYTES} \
             bytes at most. Make the image smaller, then send it again."
        ),
        details: json!({ "field": "path", "max_bytes": MAX_IMAGE_BYTES }),
    }
}

/// Read the image file at `path`: its name, for the alt text, and its
/// bytes. A path that does not exist, a path that is not a file, a file
/// that the CLI cannot read and a file over 512 KB are refused, and the
/// refusal names the path. The file is not read when it is too large. The
/// type of the file is not checked here: the server finds it from the
/// bytes.
pub fn read_image_file(path: &Path) -> Result<(String, Vec<u8>), CliError> {
    let shown = path.display();
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(path_refused(
                "VALIDATION",
                format!("The path {shown} does not exist. Give the path of an image file."),
            ));
        }
        Err(e) => {
            return Err(path_refused(
                "VALIDATION",
                format!("The CLI cannot read the path {shown}: {e}."),
            ));
        }
    };
    if !metadata.is_file() {
        return Err(path_refused(
            "VALIDATION",
            format!("The path {shown} is not a file. Give the path of an image file."),
        ));
    }
    if metadata.len() > MAX_IMAGE_BYTES as u64 {
        return Err(too_large(&shown));
    }
    // Read one byte more than the limit, and no more: a file that grows
    // after the check is not read whole.
    let unreadable = |e: std::io::Error| {
        path_refused(
            "VALIDATION",
            format!("The CLI cannot read the file {shown}: {e}."),
        )
    };
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(unreadable)?
        .take(MAX_IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(too_large(&shown));
    }
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "image".to_string());
    Ok((name, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(result: Result<(String, Vec<u8>), CliError>) -> (String, String) {
        match result {
            Err(CliError::Coded {
                code,
                text,
                details,
                auth: false,
            }) => {
                assert_eq!(details["field"], "path");
                (code, text)
            }
            other => panic!("expected a refusal of the path, got {other:?}"),
        }
    }

    /// KAIROS-T-0827: the read gives the name of the file and its bytes.
    #[test]
    fn a_file_gives_its_name_and_its_bytes() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("shot.png");
        std::fs::write(&path, b"\x89PNG\r\n\x1a\nrest").expect("write");
        let (name, bytes) = read_image_file(&path).expect("read");
        assert_eq!(name, "shot.png");
        assert_eq!(bytes, b"\x89PNG\r\n\x1a\nrest");
    }

    /// A path that does not exist, or that is not a file, is refused and
    /// named.
    #[test]
    fn a_path_that_is_not_a_file_is_refused_and_named() {
        let dir = tempfile::tempdir().expect("temp dir");
        let missing = dir.path().join("no-such.png");
        let (code, text) = refusal(read_image_file(&missing));
        assert_eq!(code, "VALIDATION");
        assert!(text.contains("no-such.png"), "{text}");
        assert!(text.contains("does not exist"), "{text}");

        let (code, text) = refusal(read_image_file(dir.path()));
        assert_eq!(code, "VALIDATION");
        assert!(text.contains(&dir.path().display().to_string()), "{text}");
        assert!(text.contains("is not a file"), "{text}");
    }

    /// A file over 512 KB is refused before it is read, with the limit.
    #[test]
    fn a_file_over_the_limit_is_refused_with_the_limit() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("large.png");
        std::fs::write(&path, vec![0u8; MAX_IMAGE_BYTES + 1]).expect("write");
        let (code, text) = refusal(read_image_file(&path));
        assert_eq!(code, "IMAGE_TOO_LARGE");
        assert!(text.contains("large.png"), "{text}");
        assert!(text.contains("512 KB"), "{text}");
        assert!(text.contains(&MAX_IMAGE_BYTES.to_string()), "{text}");
        // Exactly the limit passes.
        let path = dir.path().join("full.png");
        std::fs::write(&path, vec![0u8; MAX_IMAGE_BYTES]).expect("write");
        assert_eq!(
            read_image_file(&path).expect("read").1.len(),
            MAX_IMAGE_BYTES
        );
    }
}
