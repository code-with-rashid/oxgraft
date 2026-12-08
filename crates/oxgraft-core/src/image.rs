//! Image input (ADR 0014, GRAFT-0177, SPEC-0001 AC41-AC44): load a workspace
//! file as a `Block::Image`, for `run --image PATH` and `@shot.png` mentions.
//!
//! Fail closed: a path outside the workspace, one the approval policy denies
//! reading (e.g. `.env`), anything that is not a regular file, a file over
//! [`MAX_IMAGE_BYTES`], or one whose bytes are not PNG, JPEG, GIF or WebP (the
//! extension is not trusted) is refused with an error naming the path.

use std::io::Read;
use std::path::{Component, Path, PathBuf};

use oxgraft_seams::Block;

/// Largest image that can be attached: Anthropic's per-image limit (5 MiB).
pub const MAX_IMAGE_BYTES: u64 = 5 * 1024 * 1024;
/// Most images one message may carry, `--image` and `@` mentions together.
pub const MAX_IMAGES: usize = 20;
/// Most image bytes (decoded) one request may carry, counting every image
/// still in the conversation (review fix M2 of iterations 282-296): 20 MiB is
/// about 28 MB in base64, under Anthropic's 32 MB request limit, and every
/// later request sends the whole history again.
pub const MAX_TOTAL_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
/// File extensions an `@` mention treats as an image (case-insensitive).
pub const EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp"];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ImageError {
    #[error("image `{0}` is outside the workspace; only files inside it can be attached")]
    OutsideWorkspace(String),
    #[error("image `{0}` can't be attached: the approval rules deny reading it")]
    Denied(String),
    #[error("image `{path}` can't be read: {reason}")]
    Unreadable { path: String, reason: String },
    #[error("image `{path}` is {size} bytes; the limit is {MAX_IMAGE_BYTES} bytes (5 MiB)")]
    TooLarge { path: String, size: u64 },
    #[error("`{0}` is not a PNG, JPEG, GIF or WebP image (checked by its contents, not its name)")]
    NotAnImage(String),
    #[error("{0} images given; at most {MAX_IMAGES} can be attached to one message")]
    TooMany(usize),
    #[error(
        "images total {0} bytes; at most {MAX_TOTAL_IMAGE_BYTES} bytes (20 MiB) of images can be sent in one \
         request, counting every image still in the conversation (attach fewer or smaller images, or drop \
         earlier ones with `/compact` or `/clear` in chat)"
    )]
    TotalTooLarge(u64),
}

/// The decoded size of an image block's data (0 for other blocks).
pub fn image_bytes(block: &Block) -> u64 {
    match block {
        Block::Image { data, .. } => {
            let padding = data.bytes().rev().take_while(|&b| b == b'=').count();
            (data.len() / 4 * 3).saturating_sub(padding) as u64
        }
        _ => 0,
    }
}

/// The decoded size of all images in `blocks`.
pub fn total_bytes<'a>(blocks: impl IntoIterator<Item = &'a Block>) -> u64 {
    blocks.into_iter().map(image_bytes).sum()
}

/// Refuse a request whose images total more than [`MAX_TOTAL_IMAGE_BYTES`].
pub fn check_total(total: u64) -> Result<(), ImageError> {
    if total > MAX_TOTAL_IMAGE_BYTES { Err(ImageError::TotalTooLarge(total)) } else { Ok(()) }
}

/// The media type of `bytes`, from their magic numbers only.
pub fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// Standard base64 with padding (RFC 4648), as both APIs expect.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Whether a mention's path names an image by its extension.
pub fn has_image_extension(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Load `path` (relative to the workspace, or absolute inside it) as an image
/// block. `may_read` gets both the path as given and its workspace-relative
/// form; either one denied refuses the image, as for the `read` tool.
pub fn load(workspace: &Path, path: &str, may_read: &dyn Fn(&str) -> bool) -> Result<Block, ImageError> {
    let shown = path.to_string();
    let unreadable = |reason: String| ImageError::Unreadable { path: shown.clone(), reason };
    if path.trim().is_empty() {
        return Err(unreadable("the path is empty".into()));
    }
    let root = workspace.canonicalize().map_err(|e| unreadable(format!("workspace not accessible: {e}")))?;
    let normalized = if Path::new(path).is_absolute() {
        // An absolute path may name the workspace as given rather than its
        // canonical form (macOS `/var` vs `/private/var`): rebase it on `root`.
        let given = normalize(Path::new(path));
        let ws = std::path::absolute(workspace).map(|w| normalize(&w)).unwrap_or_else(|_| root.clone());
        match given.strip_prefix(&ws) {
            Ok(rest) if !given.starts_with(&root) => root.join(rest),
            _ => given,
        }
    } else {
        normalize(&root.join(path))
    };
    // Refused by name before the file is touched, symlink or not.
    if !normalized.starts_with(&root) {
        return Err(ImageError::OutsideWorkspace(shown));
    }
    let rel = |p: &Path| p.strip_prefix(&root).unwrap_or(p).to_string_lossy().replace('\\', "/");
    if !may_read(path) || !may_read(&rel(&normalized)) {
        return Err(ImageError::Denied(shown));
    }
    let real = normalized.canonicalize().map_err(|e| unreadable(e.to_string()))?;
    if !real.starts_with(&root) {
        return Err(ImageError::OutsideWorkspace(shown));
    }
    // A symlink inside the workspace to a denied file is denied too.
    if !may_read(&rel(&real)) {
        return Err(ImageError::Denied(shown));
    }
    let meta = std::fs::metadata(&real).map_err(|e| unreadable(e.to_string()))?;
    if !meta.is_file() {
        return Err(unreadable("not a regular file".into()));
    }
    if meta.len() > MAX_IMAGE_BYTES {
        return Err(ImageError::TooLarge { path: shown, size: meta.len() });
    }
    // Read at most one byte over the cap, in case the file grew since.
    let mut bytes = Vec::new();
    std::fs::File::open(&real)
        .and_then(|f| f.take(MAX_IMAGE_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|e| unreadable(e.to_string()))?;
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err(ImageError::TooLarge { path: shown, size: bytes.len() as u64 });
    }
    let media_type = sniff(&bytes).ok_or_else(|| ImageError::NotAnImage(shown.clone()))?;
    Ok(Block::Image { media_type: media_type.into(), data: base64(&bytes) })
}

/// Load each path in order; the first refusal fails them all, and so does a
/// total over [`MAX_TOTAL_IMAGE_BYTES`].
pub fn load_all(workspace: &Path, paths: &[String], may_read: &dyn Fn(&str) -> bool) -> Result<Vec<Block>, ImageError> {
    if paths.len() > MAX_IMAGES {
        return Err(ImageError::TooMany(paths.len()));
    }
    let blocks = paths.iter().map(|p| load(workspace, p, may_read)).collect::<Result<Vec<_>, _>>()?;
    check_total(total_bytes(&blocks))?;
    Ok(blocks)
}

/// The `@path` mentions in `task` that name an image by extension, cleaned
/// the way text mentions are, without duplicates.
pub fn mentions(task: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in task.split_whitespace() {
        let Some(rel) = word.strip_prefix('@') else { continue };
        let rel = rel.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', '"', '\'', '`']);
        if !rel.is_empty() && has_image_extension(rel) && !out.iter().any(|r| r == rel) {
            out.push(rel.to_string());
        }
    }
    out
}

/// Images mentioned in `task`, and a warning for each mention that names an
/// image file which exists but can't be attached. A mention of a missing file
/// is ignored, like any `@word` that is not a file.
///
/// `count` images are already attached to this message (`--image`) and
/// `bytes` of images are already in the request (those and the history's):
/// one cap covers both (review fix M5 of iterations 282-296), so a mention
/// past [`MAX_IMAGES`] or [`MAX_TOTAL_IMAGE_BYTES`] gets a warning and is
/// skipped rather than failing the run.
pub fn attach_mentions(
    workspace: &Path,
    task: &str,
    may_read: &dyn Fn(&str) -> bool,
    count: usize,
    bytes: u64,
) -> (Vec<Block>, Vec<String>) {
    let (mut images, mut warnings) = (Vec::new(), Vec::new());
    let mut total = bytes;
    for rel in mentions(task) {
        if count + images.len() >= MAX_IMAGES {
            warnings.push(format!("@{rel} not attached: at most {MAX_IMAGES} images per message"));
            continue;
        }
        match load(workspace, &rel, may_read) {
            Ok(block) if check_total(total + image_bytes(&block)).is_err() => warnings.push(format!(
                "@{rel} not attached: at most {MAX_TOTAL_IMAGE_BYTES} bytes (20 MiB) of images per request, \
                 counting every image still in the conversation"
            )),
            Ok(block) => {
                total += image_bytes(&block);
                images.push(block);
            }
            Err(ImageError::Unreadable { .. }) if !workspace.join(&rel).exists() => {}
            Err(e) => warnings.push(format!("@{rel} not attached: {e}")),
        }
    }
    (images, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    struct Ws(PathBuf);
    impl Ws {
        fn new(name: &str) -> Self {
            let base = std::env::temp_dir().join(format!("oxgraft-image-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            std::fs::create_dir_all(base.join("ws")).unwrap();
            Self(base)
        }
        fn ws(&self) -> PathBuf {
            self.0.join("ws")
        }
    }
    impl Drop for Ws {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    // SPEC-0001 AC42 (GRAFT-0177): formats are told by their bytes.
    #[test]
    fn sniffs_magic_bytes() {
        assert_eq!(sniff(PNG), Some("image/png"));
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("image/jpeg"));
        assert_eq!(sniff(b"GIF89a.."), Some("image/gif"));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(sniff(b"RIFF\0\0\0\0WAVEfmt "), None);
        assert_eq!(sniff(b"<svg/>"), None);
        assert_eq!(sniff(b""), None);
    }

    #[test]
    fn base64_matches_rfc_4648_vectors() {
        for (input, want) in
            [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("foobar", "Zm9vYmFy")]
        {
            assert_eq!(base64(input.as_bytes()), want, "{input}");
        }
        assert_eq!(base64(&[0xFF, 0xEF, 0xBE]), "/+++");
    }

    // SPEC-0001 AC42: the success path.
    #[test]
    fn loads_an_image_in_the_workspace() {
        let t = Ws::new("ok");
        std::fs::create_dir_all(t.ws().join("shots")).unwrap();
        std::fs::write(t.ws().join("shots/a.PNG"), PNG).unwrap();
        let block = load(&t.ws(), "shots/a.PNG", &|_| true).unwrap();
        assert_eq!(block, Block::Image { media_type: "image/png".into(), data: base64(PNG) });
        let abs = t.ws().join("shots/a.PNG").to_string_lossy().to_string();
        assert!(load(&t.ws(), &abs, &|_| true).is_ok(), "absolute paths inside the workspace work");
        // The workspace named through a symlink (as macOS `/var` is), with an
        // absolute path through the same link.
        #[cfg(unix)]
        {
            let link = t.0.join("link");
            std::os::unix::fs::symlink(t.ws(), &link).unwrap();
            let abs = link.join("shots/a.PNG").to_string_lossy().to_string();
            assert!(load(&link, &abs, &|_| true).is_ok(), "absolute path through a linked workspace");
            let out = link.join("../out.png").to_string_lossy().to_string();
            std::fs::write(t.0.join("out.png"), PNG).unwrap();
            assert_eq!(load(&link, &out, &|_| true), Err(ImageError::OutsideWorkspace(out.clone())));
        }
    }

    // SPEC-0001 AC42: one test per refusal.
    #[test]
    fn refuses_paths_outside_the_workspace() {
        let t = Ws::new("outside");
        std::fs::write(t.0.join("out.png"), PNG).unwrap();
        assert_eq!(load(&t.ws(), "../out.png", &|_| true), Err(ImageError::OutsideWorkspace("../out.png".into())));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(t.0.join("out.png"), t.ws().join("link.png")).unwrap();
            assert_eq!(load(&t.ws(), "link.png", &|_| true), Err(ImageError::OutsideWorkspace("link.png".into())));
        }
    }

    #[test]
    fn refuses_paths_the_policy_denies() {
        let t = Ws::new("denied");
        std::fs::write(t.ws().join(".env"), PNG).unwrap();
        let deny_env = |p: &str| !p.ends_with(".env");
        assert_eq!(load(&t.ws(), ".env", &deny_env), Err(ImageError::Denied(".env".into())));
        assert_eq!(load(&t.ws(), "./x/../.env", &deny_env), Err(ImageError::Denied("./x/../.env".into())));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(t.ws().join(".env"), t.ws().join("pic.png")).unwrap();
            assert_eq!(load(&t.ws(), "pic.png", &deny_env), Err(ImageError::Denied("pic.png".into())));
        }
    }

    #[test]
    fn refuses_missing_files_and_directories() {
        let t = Ws::new("missing");
        assert!(matches!(load(&t.ws(), "nope.png", &|_| true), Err(ImageError::Unreadable { .. })));
        std::fs::create_dir_all(t.ws().join("dir.png")).unwrap();
        let err = load(&t.ws(), "dir.png", &|_| true).unwrap_err();
        assert!(err.to_string().contains("not a regular file"), "{err}");
        assert!(matches!(load(&t.ws(), " ", &|_| true), Err(ImageError::Unreadable { .. })));
    }

    #[test]
    fn refuses_files_over_the_cap() {
        let t = Ws::new("large");
        let mut big = PNG.to_vec();
        big.resize(MAX_IMAGE_BYTES as usize + 1, 0);
        std::fs::write(t.ws().join("big.png"), &big).unwrap();
        assert_eq!(
            load(&t.ws(), "big.png", &|_| true),
            Err(ImageError::TooLarge { path: "big.png".into(), size: MAX_IMAGE_BYTES + 1 })
        );
        big.truncate(MAX_IMAGE_BYTES as usize);
        std::fs::write(t.ws().join("max.png"), &big).unwrap();
        assert!(load(&t.ws(), "max.png", &|_| true).is_ok(), "exactly 5 MiB is fine");
    }

    #[test]
    fn refuses_non_images_whatever_their_name() {
        let t = Ws::new("fake");
        std::fs::write(t.ws().join("notes.png"), "just text").unwrap();
        assert_eq!(load(&t.ws(), "notes.png", &|_| true), Err(ImageError::NotAnImage("notes.png".into())));
    }

    #[test]
    fn refuses_too_many_images() {
        let t = Ws::new("many");
        std::fs::write(t.ws().join("a.png"), PNG).unwrap();
        let paths = vec!["a.png".to_string(); MAX_IMAGES + 1];
        assert_eq!(load_all(&t.ws(), &paths, &|_| true), Err(ImageError::TooMany(MAX_IMAGES + 1)));
        assert_eq!(load_all(&t.ws(), &paths[..2], &|_| true).unwrap().len(), 2);
    }

    // SPEC-0001 AC44: `@` mentions of image files attach the image; a mention of
    // a missing file is ignored, one that can't be attached gives a warning.
    #[test]
    fn mentions_attach_images_and_warn_about_refusals() {
        let t = Ws::new("mentions");
        std::fs::write(t.ws().join("shot.png"), PNG).unwrap();
        std::fs::write(t.ws().join("fake.jpg"), "text").unwrap();
        assert_eq!(mentions("see @shot.png, @shot.png and @src/lib.rs or me@x.png"), vec!["shot.png"]);
        let (images, warnings) =
            attach_mentions(&t.ws(), "what is @shot.png? and @fake.jpg and @gone.webp", &|_| true, 0, 0);
        assert_eq!(images.len(), 1);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("@fake.jpg not attached") && warnings[0].contains("not a PNG"), "{warnings:?}");
        let (images, warnings) = attach_mentions(&t.ws(), "what is @shot.png", &|p| p != "shot.png", 0, 0);
        assert!(images.is_empty());
        assert!(warnings[0].contains("deny"), "{warnings:?}");
    }

    // SPEC-0001 AC45 (review fix M2 of iterations 282-296): sizes are counted
    // decoded, and `--image` paths totalling over 20 MiB are refused with a
    // typed error before anything is sent.
    #[test]
    fn refuses_images_over_the_total_cap() {
        for n in [0, 1, 2, 3, 4, 5, 6] {
            let block = Block::Image { media_type: "image/png".into(), data: base64(&vec![7u8; n]) };
            assert_eq!(image_bytes(&block), n as u64, "{n}");
        }
        assert_eq!(image_bytes(&Block::text("abcd")), 0);
        let t = Ws::new("total");
        let mut big = PNG.to_vec();
        big.resize(MAX_IMAGE_BYTES as usize, 0);
        std::fs::write(t.ws().join("big.png"), &big).unwrap();
        let four = vec!["big.png".to_string(); 4];
        assert_eq!(total_bytes(&load_all(&t.ws(), &four, &|_| true).unwrap()), MAX_TOTAL_IMAGE_BYTES);
        let five = vec!["big.png".to_string(); 5];
        let err = load_all(&t.ws(), &five, &|_| true).unwrap_err();
        assert_eq!(err, ImageError::TotalTooLarge(5 * MAX_IMAGE_BYTES));
        assert!(err.to_string().contains("20 MiB") && err.to_string().contains("every image"), "{err}");
        assert_eq!(check_total(MAX_TOTAL_IMAGE_BYTES), Ok(()));
    }

    // SPEC-0001 AC46 (review fix M5 of iterations 282-296): `@` mentions share
    // the caps with images already attached (`--image`) and in the history;
    // one past either cap is skipped with a warning, never failing the run.
    #[test]
    fn mentions_share_the_caps_with_other_images() {
        let t = Ws::new("mention-caps");
        std::fs::write(t.ws().join("a.png"), PNG).unwrap();
        std::fs::write(t.ws().join("b.png"), PNG).unwrap();
        let (images, warnings) = attach_mentions(&t.ws(), "@a.png @b.png", &|_| true, MAX_IMAGES - 1, 0);
        assert_eq!(images.len(), 1);
        assert_eq!(warnings, vec![format!("@b.png not attached: at most {MAX_IMAGES} images per message")]);
        let room = PNG.len() as u64;
        let (images, warnings) = attach_mentions(&t.ws(), "@a.png @b.png", &|_| true, 0, MAX_TOTAL_IMAGE_BYTES - room);
        assert_eq!(images.len(), 1, "{warnings:?}");
        assert!(
            warnings.len() == 1 && warnings[0].starts_with("@b.png not attached") && warnings[0].contains("20 MiB")
        );
    }
}
