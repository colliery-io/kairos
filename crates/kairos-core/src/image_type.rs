//! The type of an image that the content of an item can show
//! (KAIROS-T-0822, COLLIERY-I-0730; the rules are KAIROS-A-0091).
//!
//! Kairos takes png, jpeg, gif and webp. It finds the type from the first
//! bytes of the file ([`ImageType::of`]), never from the name of the file or
//! from the `Content-Type` of the sender: the two are what the sender says,
//! and a file that says one type and holds another must not pass.
//!
//! SVG is not a type of the list. An SVG file is a document that can hold a
//! script, so Kairos does not serve one from its own origin.

/// The largest image that Kairos takes: 512 KB.
pub const MAX_IMAGE_BYTES: usize = 512 * 1024;

/// The days that an image that is not in use stays (KAIROS-A-0091 rule 8):
/// 3 days after its last use, or after its upload if no content named it.
pub const UNUSED_IMAGE_DAYS: i64 = 3;

/// The default of `KAIROS_IMAGE_UPLOAD_LIMIT_PER_HOUR` (KAIROS-T-0843): the
/// images that one agent key, or one person with no key, can upload in one
/// hour.
pub const UPLOADS_PER_HOUR: u32 = 60;

/// The start of the URL of an image on the Kairos host. The id of the image
/// follows.
pub const IMAGE_PATH_PREFIX: &str = "/images/";

/// A type of image that Kairos takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImageType {
    Png,
    Jpeg,
    Gif,
    Webp,
}

impl ImageType {
    /// Each type, in the order of the refusal text.
    pub const ALL: [ImageType; 4] = [
        ImageType::Png,
        ImageType::Jpeg,
        ImageType::Gif,
        ImageType::Webp,
    ];

    /// The type of the file that starts with `bytes`. `None`: the bytes are
    /// not the start of a png, jpeg, gif or webp file.
    pub fn of(bytes: &[u8]) -> Option<ImageType> {
        const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        if bytes.starts_with(PNG) {
            return Some(ImageType::Png);
        }
        if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            return Some(ImageType::Jpeg);
        }
        if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            return Some(ImageType::Gif);
        }
        // RIFF, 4 bytes of length, then WEBP.
        if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
            return Some(ImageType::Webp);
        }
        None
    }

    /// The media type, as the `Content-Type` of the image.
    pub fn media_type(self) -> &'static str {
        match self {
            ImageType::Png => "image/png",
            ImageType::Jpeg => "image/jpeg",
            ImageType::Gif => "image/gif",
            ImageType::Webp => "image/webp",
        }
    }

    /// The type of a stored media type.
    pub fn from_media_type(media_type: &str) -> Option<ImageType> {
        ImageType::ALL
            .into_iter()
            .find(|t| t.media_type() == media_type)
    }

    /// The short name, for a message: `png`, `jpeg`, `gif`, `webp`.
    pub fn name(self) -> &'static str {
        match self {
            ImageType::Png => "png",
            ImageType::Jpeg => "jpeg",
            ImageType::Gif => "gif",
            ImageType::Webp => "webp",
        }
    }
}

/// The alt text of an image from the name that the sender gave: no
/// character that ends the alt text of markdown or starts a new line, at
/// most 100 characters, and `image` when nothing is left.
pub fn alt_text(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !matches!(c, '[' | ']' | '\\' | '`' | '<' | '>') && !c.is_control())
        .take(100)
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        "image".to_string()
    } else {
        cleaned.to_string()
    }
}

/// The path of the image `id` on the Kairos host.
pub fn image_path(id: &str) -> String {
    format!("{IMAGE_PATH_PREFIX}{id}")
}

/// The markdown that shows the image `id` with the alt text of `name`.
pub fn image_markdown(name: &str, id: &str) -> String {
    format!("![{}]({})", alt_text(name), image_path(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_type_comes_from_the_first_bytes() {
        let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0];
        assert_eq!(ImageType::of(&png), Some(ImageType::Png));
        assert_eq!(
            ImageType::of(&[0xFF, 0xD8, 0xFF, 0xE0]),
            Some(ImageType::Jpeg)
        );
        assert_eq!(ImageType::of(b"GIF89a...."), Some(ImageType::Gif));
        assert_eq!(ImageType::of(b"GIF87a...."), Some(ImageType::Gif));
        assert_eq!(
            ImageType::of(b"RIFF\x10\x00\x00\x00WEBPVP8 "),
            Some(ImageType::Webp)
        );
    }

    #[test]
    fn a_file_that_is_not_an_image_has_no_type() {
        assert_eq!(ImageType::of(b""), None);
        assert_eq!(
            ImageType::of(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>"),
            None
        );
        assert_eq!(ImageType::of(b"<?xml version=\"1.0\"?><svg/>"), None);
        assert_eq!(ImageType::of(b"%PDF-1.7"), None);
        // RIFF of another kind (a wav file) is not webp.
        assert_eq!(ImageType::of(b"RIFF\x10\x00\x00\x00WAVEfmt "), None);
        // The start of a png that is cut is not a png.
        assert_eq!(ImageType::of(&[0x89, b'P', b'N']), None);
    }

    #[test]
    fn each_media_type_reads_back() {
        for t in ImageType::ALL {
            assert_eq!(ImageType::from_media_type(t.media_type()), Some(t));
        }
        assert_eq!(ImageType::from_media_type("image/svg+xml"), None);
    }

    #[test]
    fn the_alt_text_cannot_break_the_markdown() {
        assert_eq!(alt_text("shot.png"), "shot.png");
        assert_eq!(alt_text("a]b[c"), "abc");
        assert_eq!(alt_text("line\nbreak"), "linebreak");
        assert_eq!(alt_text("  "), "image");
        assert_eq!(alt_text(""), "image");
        assert_eq!(alt_text(&"x".repeat(300)).len(), 100);
        assert_eq!(
            image_markdown("shot](x)", "0000"),
            "![shot(x)](/images/0000)"
        );
    }
}
