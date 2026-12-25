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
//! bytes go through the model. The tool reads only in the folders of
//! [`upload_folders`] ([`confine`], KAIROS-T-0844); the command reads each
//! path, because a person runs it.

use std::io::Read as _;
use std::path::{Path, PathBuf};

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

/// True for a folder that is too wide to be a limit: the root of the file
/// system, or the home folder of the person (`home`, a real path).
fn too_wide(folder: &Path, home: Option<&Path>) -> bool {
    folder.parent().is_none() || home.is_some_and(|home| folder == home)
}

/// The folders that the tool `upload_image` of `kairos mcp-proxy` reads
/// (KAIROS-T-0844, KAIROS-A-0091 rule 5): the folder of the session
/// ([`crate::project_config::folder_here`]: `CLAUDE_PROJECT_DIR`, else the
/// folder where the proxy runs), the temp folder of the process, and
/// `/tmp`. Each is its real path, so that a file is compared with it after
/// its symlinks are resolved. A folder that does not exist is not in the
/// list.
///
/// A folder that is the root or the home folder is not in the list either:
/// a proxy that starts in the home folder would else read each file of the
/// person. Stderr then names the folder.
pub fn upload_folders() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .and_then(|home| std::fs::canonicalize(home).ok());
    let mut candidates = vec![
        crate::project_config::folder_here(),
        Some(std::env::temp_dir()),
    ];
    if cfg!(unix) {
        candidates.push(Some(PathBuf::from("/tmp")));
    }
    folders_of(candidates.into_iter().flatten(), home.as_deref())
}

/// The real paths of `candidates`, each one time, without a folder that
/// does not exist and without a folder that is too wide.
fn folders_of(candidates: impl Iterator<Item = PathBuf>, home: Option<&Path>) -> Vec<PathBuf> {
    let mut folders = Vec::new();
    for folder in candidates {
        let Ok(real) = std::fs::canonicalize(&folder) else {
            continue;
        };
        if too_wide(&real, home) {
            eprintln!(
                "kairos mcp-proxy: upload_image does not read in {}: the root and the home \
                 folder are too wide. Start the session in the folder of a project.",
                real.display()
            );
            continue;
        }
        if !folders.contains(&real) {
            folders.push(real);
        }
    }
    folders
}

/// The real path of `path` (symlinks and `..` resolved), when it is in one
/// of the folders `allowed` or below one. Else a refusal `PATH_NOT_ALLOWED`
/// that names the path and the folders. An agent gives the path, so the
/// tool must not read each file of the computer: only a file of the
/// session or a temp file. The caller reads the path that this gives, not
/// the path that the agent gave.
///
/// The refusal is the same for a path outside the folders that exists and
/// for one that does not: the tool does not tell which files the computer
/// has. Only a missing file in an allowed folder gets "does not exist"
/// (the refusal of [`read_image_file`]).
///
/// What the check cannot stop: a hard link in an allowed folder to a file
/// outside, and a folder of the real path that becomes a symlink after
/// the check. Each needs a write in an allowed folder, which a caller of
/// the tool does not have.
pub fn confine(path: &Path, allowed: &[PathBuf]) -> Result<PathBuf, CliError> {
    let inside = |real: &Path| allowed.iter().any(|folder| real.starts_with(folder));
    if let Ok(real) = std::fs::canonicalize(path) {
        if inside(&real) {
            return Ok(real);
        }
    } else if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        && let Ok(parent) = std::fs::canonicalize(parent)
        && inside(&parent)
    {
        // The folder is allowed and the file is not there (or the CLI
        // cannot read it): the words of the command.
        return match read_image_file(&parent.join(name)) {
            Err(refusal) => Err(refusal),
            Ok(_) => Ok(parent.join(name)),
        };
    }
    let folders: Vec<String> = allowed
        .iter()
        .map(|folder| folder.display().to_string())
        .collect();
    let list = if folders.is_empty() {
        "no folder (the folder of the session is the root or the home folder)".to_string()
    } else {
        folders.join(", ")
    };
    Err(CliError::Coded {
        auth: false,
        code: "PATH_NOT_ALLOWED".to_string(),
        text: format!(
            "upload_image does not read the path {}. It reads a file only in the folder of \
             the session (not the home folder) or in a temp folder: {list}. Copy the image \
             into one of these folders, or run `kairos images upload` in a shell.",
            path.display()
        ),
        details: json!({ "field": "path", "allowed": folders }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// KAIROS-T-0844: the tool reads a file in an allowed folder or below
    /// it, and refuses each other path with the folders in the text.
    #[test]
    fn the_tool_reads_only_in_its_folders() {
        let session = tempfile::tempdir().expect("temp dir");
        let outside = tempfile::tempdir().expect("temp dir");
        let allowed = vec![std::fs::canonicalize(session.path()).expect("real path")];
        std::fs::create_dir(session.path().join("shots")).expect("folder");
        let inside = session.path().join("shots").join("shot.png");
        std::fs::write(&inside, b"png").expect("write");
        let secret = outside.path().join("secret.png");
        std::fs::write(&secret, b"png").expect("write");

        assert_eq!(
            confine(&inside, &allowed).expect("allowed"),
            std::fs::canonicalize(&inside).expect("real path")
        );

        let refused = |path: &Path| match confine(path, &allowed) {
            Err(CliError::Coded {
                code,
                text,
                details,
                ..
            }) => {
                assert_eq!(code, "PATH_NOT_ALLOWED", "{text}");
                assert_eq!(details["field"], "path");
                assert_eq!(details["allowed"][0], allowed[0].display().to_string());
                assert!(text.contains(&allowed[0].display().to_string()), "{text}");
                text
            }
            other => panic!("expected PATH_NOT_ALLOWED, got {other:?}"),
        };
        // A file of another folder.
        let text = refused(&secret);
        assert!(text.contains("secret.png"), "{text}");
        // `..` that leaves the folder.
        let name = outside.path().file_name().expect("name");
        refused(&session.path().join("..").join(name).join("secret.png"));
        // A folder with the same start of its name is not below the folder.
        let sibling = PathBuf::from(format!("{}-other", session.path().display()));
        std::fs::create_dir(&sibling).expect("folder");
        std::fs::write(sibling.join("x.png"), b"png").expect("write");
        refused(&sibling.join("x.png"));
        std::fs::remove_dir_all(&sibling).expect("remove");
    }

    /// A symlink in an allowed folder to a file outside is refused: the
    /// check is on the real path.
    #[cfg(unix)]
    #[test]
    fn a_symlink_out_of_the_folder_is_refused() {
        let session = tempfile::tempdir().expect("temp dir");
        let outside = tempfile::tempdir().expect("temp dir");
        let allowed = vec![std::fs::canonicalize(session.path()).expect("real path")];
        let secret = outside.path().join("secret.png");
        std::fs::write(&secret, b"png").expect("write");
        let link = session.path().join("link.png");
        std::os::unix::fs::symlink(&secret, &link).expect("symlink");
        match confine(&link, &allowed) {
            Err(CliError::Coded { code, text, .. }) => {
                assert_eq!(code, "PATH_NOT_ALLOWED");
                // The path that the agent gave, not the target of the link.
                assert!(text.contains("link.png"), "{text}");
                assert!(!text.contains("secret.png"), "{text}");
            }
            other => panic!("expected PATH_NOT_ALLOWED, got {other:?}"),
        }
        // A symlink to a file in the folder is read, by its real path.
        let real = session.path().join("real.png");
        std::fs::write(&real, b"png").expect("write");
        let inner = session.path().join("inner.png");
        std::os::unix::fs::symlink(&real, &inner).expect("symlink");
        assert_eq!(
            confine(&inner, &allowed).expect("allowed"),
            std::fs::canonicalize(&real).expect("real path")
        );
    }

    /// A path that does not exist gets the refusal of the read, not
    /// `PATH_NOT_ALLOWED`.
    #[test]
    fn a_path_that_does_not_exist_is_named() {
        let session = tempfile::tempdir().expect("temp dir");
        let allowed = vec![std::fs::canonicalize(session.path()).expect("real path")];
        let (code, text) = refusal(
            confine(&session.path().join("no-such.png"), &allowed).map(|_| (String::new(), vec![])),
        );
        assert_eq!(code, "VALIDATION");
        assert!(
            text.contains("no-such.png") && text.contains("does not exist"),
            "{text}"
        );
    }

    /// A path outside the folders gets the same refusal when it exists and
    /// when it does not: the tool does not tell which files there are.
    #[test]
    fn a_path_outside_is_refused_the_same_when_it_does_not_exist() {
        let session = tempfile::tempdir().expect("temp dir");
        let outside = tempfile::tempdir().expect("temp dir");
        let allowed = vec![std::fs::canonicalize(session.path()).expect("real path")];
        std::fs::write(outside.path().join("there.png"), b"png").expect("write");
        for name in ["there.png", "not-there.png"] {
            match confine(&outside.path().join(name), &allowed) {
                Err(CliError::Coded { code, text, .. }) => {
                    assert_eq!(code, "PATH_NOT_ALLOWED", "{name}: {text}");
                    assert!(!text.contains("does not exist"), "{text}");
                }
                other => panic!("expected PATH_NOT_ALLOWED for {name}, got {other:?}"),
            }
        }
    }

    /// The temp folder is a folder of the tool: a file below it is read.
    #[test]
    fn a_file_in_the_temp_folder_is_read() {
        let temp = std::fs::canonicalize(std::env::temp_dir()).expect("temp");
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("shot.png");
        std::fs::write(&file, b"png").expect("write");
        assert_eq!(
            confine(&file, &[temp]).expect("allowed"),
            std::fs::canonicalize(&file).expect("real path")
        );
    }

    /// The folders of the tool are real paths: the folder of the session
    /// first, then the temp folders. The root and the home folder are too
    /// wide, and a folder that does not exist is not a folder of the tool.
    #[test]
    fn the_folders_of_the_tool_are_real_and_not_too_wide() {
        let folders = upload_folders();
        let temp = std::fs::canonicalize(std::env::temp_dir()).expect("temp");
        assert!(folders.contains(&temp), "{folders:?}");
        #[cfg(unix)]
        assert!(
            folders.contains(&std::fs::canonicalize("/tmp").expect("/tmp")),
            "{folders:?}"
        );
        for folder in &folders {
            assert_eq!(&std::fs::canonicalize(folder).expect("real"), folder);
        }

        let session = tempfile::tempdir().expect("temp dir");
        let home = tempfile::tempdir().expect("temp dir");
        let real = |dir: &tempfile::TempDir| std::fs::canonicalize(dir.path()).expect("real");
        let candidates = vec![
            session.path().to_path_buf(),
            home.path().to_path_buf(),
            PathBuf::from("/"),
            session.path().join("no-such-folder"),
            session.path().to_path_buf(),
        ];
        assert_eq!(
            folders_of(candidates.into_iter(), Some(&real(&home))),
            [real(&session)],
            "the session folder one time; not the home folder, the root or a missing folder"
        );
    }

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
