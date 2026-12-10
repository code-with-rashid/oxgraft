//! Image input (ADR 0014, GRAFT-0177, SPEC-0001 AC41-AC44): load a workspace
//! file as a `Block::Image`, for `run --image PATH` and `@shot.png` mentions.
//! Images tools return (ADR 0016, GRAFT-0181) pass [`admit_tool_images`].
//!
//! Fail closed: a path outside the workspace, one the approval policy denies
//! reading (e.g. `.env`), anything that is not a regular file, a file over
//! [`MAX_IMAGE_BYTES`], or one whose bytes are not PNG, JPEG, GIF or WebP (the
//! extension is not trusted) is refused with an error naming the path.

use std::io::Read;
use std::path::{Component, Path, PathBuf};

use oxgraft_seams::{Block, ToolImage, ToolOutput};

/// Largest image (decoded bytes) that can be sent: 3.75 MiB, which is 5 MiB
/// once base64-encoded (review fix C2, iteration 337). The APIs measure the
/// per-image limit on the base64 data: 5 MB on Bedrock and Vertex, 10 MB on
/// Anthropic's own API; the lowest one holds everywhere.
pub const MAX_IMAGE_BYTES: u64 = MAX_IMAGE_ENCODED_BYTES / 4 * 3;
/// The per-image limit on the base64 data the API sees.
pub const MAX_IMAGE_ENCODED_BYTES: u64 = 5 * 1024 * 1024;
/// Most images one request may carry, counting the history (review fix C2,
/// iteration 337): 100 for models with a 200k context (600 for others).
pub const MAX_REQUEST_IMAGES: usize = 100;
/// Largest width or height of an image, in pixels.
pub const MAX_DIMENSION: u32 = 8000;
/// Past this many images in one request, every image in it must be at most
/// [`MAX_DIMENSION_MANY`] pixels on each side.
pub const MANY_IMAGES: usize = 20;
/// The per-side limit for a request with more than [`MANY_IMAGES`] images.
pub const MAX_DIMENSION_MANY: u32 = 2000;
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
    #[error(
        "image `{path}` is {size} bytes; the limit is {MAX_IMAGE_BYTES} bytes (3.75 MiB, which is 5 MiB \
         base64-encoded, the API's per-image limit)"
    )]
    TooLarge { path: String, size: u64 },
    #[error("image `{path}` can't be attached: {reason}")]
    Dimensions { path: String, reason: String },
    #[error(
        "{0} images in one request; at most {MAX_REQUEST_IMAGES} can be sent, counting every image still in the \
         conversation (drop earlier ones with `/compact` or `/clear` in chat)"
    )]
    TooManyInRequest(usize),
    #[error(
        "image `{path}` is {width}x{height} px; with more than {MANY_IMAGES} images in one request (counting the \
         conversation's) each must be at most {MAX_DIMENSION_MANY} px on each side (use a smaller image, or drop \
         earlier ones with `/compact` or `/clear` in chat)"
    )]
    TooLargeForMany { path: String, width: u32, height: u32 },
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

/// The decoded size of an image block's data, or of the images in a tool
/// result (ADR 0016); 0 for other blocks.
pub fn image_bytes(block: &Block) -> u64 {
    match block {
        Block::Image { data, .. } => oxgraft_seams::model::base64_decoded_len(data),
        Block::ToolResult { images, .. } => images.iter().map(ToolImage::size).sum(),
        _ => 0,
    }
}

/// How many images `block` carries: 1 for an image, a tool result's count.
pub fn image_count(block: &Block) -> usize {
    match block {
        Block::Image { .. } => 1,
        Block::ToolResult { images, .. } => images.len(),
        _ => 0,
    }
}

/// The width and height in pixels of a PNG, JPEG, GIF or WebP image, read
/// from its header (review fix C2, iteration 337); `None` if they can't be
/// read, which callers treat as a refusal.
pub fn dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let be16 = |i: usize| bytes.get(i..i + 2).map(|b| u32::from(u16::from_be_bytes([b[0], b[1]])));
    let le16 = |i: usize| bytes.get(i..i + 2).map(|b| u32::from(u16::from_le_bytes([b[0], b[1]])));
    let be32 = |i: usize| bytes.get(i..i + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let le24 = |i: usize| bytes.get(i..i + 3).map(|b| u32::from_le_bytes([b[0], b[1], b[2], 0]));
    let found = match sniff(bytes)? {
        "image/png" if bytes.get(12..16) == Some(b"IHDR") => (be32(16)?, be32(20)?),
        "image/gif" => (le16(6)?, le16(8)?),
        "image/webp" => match bytes.get(12..16)? {
            b"VP8 " if bytes.get(23..26) == Some(&[0x9d, 0x01, 0x2a]) => (le16(26)? & 0x3fff, le16(28)? & 0x3fff),
            b"VP8L" if bytes.get(20) == Some(&0x2f) => {
                let bits = u32::from_le_bytes(bytes.get(21..25)?.try_into().ok()?);
                ((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1)
            }
            b"VP8X" => (le24(24)? + 1, le24(27)? + 1),
            _ => return None,
        },
        "image/jpeg" => {
            // Walk the segments to the first start-of-frame marker.
            let mut i = 2;
            loop {
                if *bytes.get(i)? != 0xFF {
                    return None;
                }
                let marker = *bytes.get(i + 1)?;
                match marker {
                    0xFF => i += 1,
                    0x01 | 0xD0..=0xD8 => i += 2,
                    0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => break (be16(i + 7)?, be16(i + 5)?),
                    0xD9 | 0xDA => return None,
                    _ => i += 2 + usize::try_from(be16(i + 2)?).ok()?,
                }
            }
        }
        _ => return None,
    };
    (found.0 > 0 && found.1 > 0).then_some(found)
}

/// [`dimensions`] of base64 `data`: the header is decoded first, the whole
/// image only for a JPEG whose frame header comes later.
pub fn encoded_dimensions(data: &str) -> Option<(u32, u32)> {
    dimensions(&oxgraft_seams::model::base64_prefix(data, 64 * 1024))
        .or_else(|| dimensions(&oxgraft_seams::model::base64_prefix(data, data.len() / 4 * 3 + 3)))
}

/// Why an image of these dimensions (or unreadable ones) can't be sent at
/// all: over [`MAX_DIMENSION`] on a side, or a size that can't be read.
pub fn dimension_refusal(dims: Option<(u32, u32)>) -> Option<String> {
    match dims {
        None => Some("its size in pixels can't be read from its header".into()),
        Some((w, h)) if w.max(h) > MAX_DIMENSION => {
            Some(format!("it is {w}x{h} px; the limit is {MAX_DIMENSION} px on each side"))
        }
        Some(_) => None,
    }
}

/// What the agent loop knows when a tool returns images (GRAFT-0181).
#[derive(Debug, Clone, Default)]
pub struct ToolImageBudget {
    /// The user opted in (`read_images`); off, every image is refused.
    pub enabled: bool,
    /// Why the current model can't take images, if it can't.
    pub model_refusal: Option<String>,
    /// Images already in this tool-results message.
    pub in_message: usize,
    /// Image bytes (decoded) the next request carries already: the history's
    /// and this message's so far.
    pub bytes: u64,
    /// Images the next request carries already: the history's (as sent,
    /// without elided results) and this message's so far (review fix C2).
    pub in_request: usize,
}

/// Keep the images of a tool's output that pass every check, in order, and
/// replace each one that doesn't with a text note naming its type, size and
/// why (ADR 0016, SPEC-0001 AC52-AC55): images from tools are off, the model
/// can't take images, the bytes are not a PNG, JPEG, GIF or WebP whatever the
/// tool said, over 5 MiB base64-encoded, over 8000 px on a side (or of a size
/// that can't be read), past 20 images in one message, past 100 images or
/// 20 MiB in the request, or over 2000 px on a side once the request holds
/// more than 20 images (review fix C2, iteration 337; older images over that
/// are named in text at request time, [`fit_request`]). A note never fails
/// the run. Each kept image gets a line saying it
/// is attached, so the model knows which it is seeing.
pub fn admit_tool_images(mut output: ToolOutput, budget: &ToolImageBudget) -> ToolOutput {
    if output.images.is_empty() {
        return output;
    }
    let (mut count, mut bytes, mut in_request) = (budget.in_message, budget.bytes, budget.in_request);
    let mut kept = Vec::new();
    for image in std::mem::take(&mut output.images) {
        let size = image.size();
        let sniffed = sniff(&oxgraft_seams::model::base64_prefix(&image.data, 12));
        let refusal = if !budget.enabled {
            Some("images from tools are off (set `read_images = true` to allow them)".to_string())
        } else if let Some(why) = &budget.model_refusal {
            Some(why.clone())
        } else if sniffed != Some(image.media_type.as_str()) {
            Some("its bytes are not a PNG, JPEG, GIF or WebP image".to_string())
        } else if image.data.len() as u64 > MAX_IMAGE_ENCODED_BYTES {
            Some(format!(
                "over the per-image limit of 5 MiB base64-encoded ({MAX_IMAGE_BYTES} bytes, 3.75 MiB, decoded)"
            ))
        } else if let Some(why) = dimension_refusal(encoded_dimensions(&image.data)) {
            Some(why)
        } else if count >= MAX_IMAGES {
            Some(format!("at most {MAX_IMAGES} images per message"))
        } else if in_request >= MAX_REQUEST_IMAGES {
            Some(format!(
                "at most {MAX_REQUEST_IMAGES} images per request, counting every image still in the conversation \
                 (`/compact` or `/clear` in chat drops earlier ones)"
            ))
        } else if let Some((w, h)) = encoded_dimensions(&image.data)
            && in_request + 1 > MANY_IMAGES
            && w.max(h) > MAX_DIMENSION_MANY
        {
            Some(format!(
                "it is {w}x{h} px; with more than {MANY_IMAGES} images in a request each must be at most \
                 {MAX_DIMENSION_MANY} px on each side"
            ))
        } else if check_total(bytes + size).is_err() {
            Some(format!(
                "at most {MAX_TOTAL_IMAGE_BYTES} bytes (20 MiB) of images per request, counting every image still in \
                 the conversation (`/compact` or `/clear` in chat drops earlier ones)"
            ))
        } else {
            None
        };
        let media_type = &image.media_type;
        if !output.content.is_empty() && !output.content.ends_with('\n') {
            output.content.push('\n');
        }
        match refusal {
            Some(why) => {
                output.content.push_str(&format!("[image not attached ({media_type}, {size} bytes): {why}]"));
            }
            None => {
                output.content.push_str(&format!("[image attached: {media_type}, {size} bytes]"));
                count += 1;
                in_request += 1;
                bytes += size;
                kept.push(image);
            }
        }
    }
    output.images = kept;
    output
}

/// Where an image sits in a request: message, block, and for a tool result
/// the index in its images.
struct Placed {
    message: usize,
    block: usize,
    image: Option<usize>,
    max_side: Option<u32>,
    oversized: Option<String>,
}

/// `messages` (a request about to be sent) with the images that would make
/// the API reject it named in text instead, and how many were (review fix
/// C2, iteration 337). The history keeps them (append-only); only this
/// request changes. Refused, oldest first: any image over 5 MiB
/// base64-encoded, over 8000 px or of unreadable size; then the oldest images
/// past 100 in the request; then, while it holds more than 20, the oldest
/// over 2000 px on a side. Images saved before these checks existed, or kept
/// across a model switch, so can't break every later request.
pub fn fit_request(mut messages: Vec<oxgraft_seams::Message>) -> (Vec<oxgraft_seams::Message>, usize) {
    let mut placed: Vec<Placed> = Vec::new();
    for (m, message) in messages.iter().enumerate() {
        for (b, block) in message.content.iter().enumerate() {
            let datas: Vec<(Option<usize>, &str)> = match block {
                Block::Image { data, .. } => vec![(None, data.as_str())],
                Block::ToolResult { images, .. } => {
                    images.iter().enumerate().map(|(i, img)| (Some(i), img.data.as_str())).collect()
                }
                _ => continue,
            };
            for (image, data) in datas {
                let dims = encoded_dimensions(data);
                let oversized = if data.len() as u64 > MAX_IMAGE_ENCODED_BYTES {
                    Some("it is over the per-image limit of 5 MiB base64-encoded".to_string())
                } else {
                    dimension_refusal(dims)
                };
                placed.push(Placed { message: m, block: b, image, max_side: dims.map(|(w, h)| w.max(h)), oversized });
            }
        }
    }
    let mut dropped: Vec<(usize, String)> =
        placed.iter().enumerate().filter_map(|(i, p)| p.oversized.clone().map(|why| (i, why))).collect();
    let kept = |dropped: &Vec<(usize, String)>| {
        (0..placed.len()).filter(|i| !dropped.iter().any(|(d, _)| d == i)).collect::<Vec<_>>()
    };
    let mut left = kept(&dropped);
    while left.len() > MAX_REQUEST_IMAGES {
        dropped.push((left[0], format!("a request carries at most {MAX_REQUEST_IMAGES} images")));
        left = kept(&dropped);
    }
    while left.len() > MANY_IMAGES {
        let Some(&big) = left.iter().find(|&&i| placed[i].max_side.is_some_and(|s| s > MAX_DIMENSION_MANY)) else {
            break;
        };
        dropped.push((
            big,
            format!(
                "with more than {MANY_IMAGES} images in a request each must be at most {MAX_DIMENSION_MANY} px on \
                 each side"
            ),
        ));
        left = kept(&dropped);
    }
    // Rewrite from the last image back, so earlier indexes stay valid.
    dropped.sort_by_key(|(i, _)| std::cmp::Reverse(*i));
    for (i, why) in &dropped {
        let p = &placed[*i];
        let block = &mut messages[p.message].content[p.block];
        if let (Block::ToolResult { content, images, .. }, Some(at)) = (&mut *block, p.image) {
            let image = images.remove(at);
            content.push_str(&format!(
                "\n[The tool returned an image ({}, {} bytes); it is not sent with this request: {why}.]",
                image.media_type,
                image.size()
            ));
        } else if let Block::Image { media_type, data } = &*block {
            let note = format!(
                "[An image the user attached earlier ({media_type}, {} bytes) is not sent with this request: \
                 {why}.]",
                oxgraft_seams::model::base64_decoded_len(data)
            );
            *block = Block::text(note);
        }
    }
    (messages, dropped.len())
}

/// The decoded size of all images in `blocks`.
pub fn total_bytes<'a>(blocks: impl IntoIterator<Item = &'a Block>) -> u64 {
    blocks.into_iter().map(image_bytes).sum()
}

/// Refuse a request whose images total more than [`MAX_TOTAL_IMAGE_BYTES`].
pub fn check_total(total: u64) -> Result<(), ImageError> {
    if total > MAX_TOTAL_IMAGE_BYTES { Err(ImageError::TotalTooLarge(total)) } else { Ok(()) }
}

/// The media type of `bytes`, from their magic numbers only (shared with the
/// `read` tool through the seam, ADR 0016).
pub use oxgraft_seams::model::sniff_image as sniff;

/// Standard base64 with padding (RFC 4648), as both APIs expect.
pub use oxgraft_seams::model::base64;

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
    if let Some(reason) = dimension_refusal(dimensions(&bytes)) {
        return Err(ImageError::Dimensions { path: shown, reason });
    }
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

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01";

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
        assert!(load(&t.ws(), "max.png", &|_| true).is_ok(), "exactly the cap (5 MiB base64-encoded) is fine");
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
        let five = vec!["big.png".to_string(); 5];
        assert_eq!(total_bytes(&load_all(&t.ws(), &five, &|_| true).unwrap()), 5 * MAX_IMAGE_BYTES);
        let six = vec!["big.png".to_string(); 6];
        let err = load_all(&t.ws(), &six, &|_| true).unwrap_err();
        assert_eq!(err, ImageError::TotalTooLarge(6 * MAX_IMAGE_BYTES));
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

    fn with_images(images: Vec<ToolImage>) -> ToolOutput {
        ToolOutput { images, ..ToolOutput::ok("`a.png` is an image") }
    }

    fn open() -> ToolImageBudget {
        ToolImageBudget { enabled: true, ..ToolImageBudget::default() }
    }

    // SPEC-0001 AC52 (GRAFT-0181): an image that passes every check is kept, and
    // the text says it is attached; output without images is left alone.
    #[test]
    fn tool_images_within_the_caps_are_kept() {
        let png = ToolImage::from_bytes(PNG).unwrap();
        let out = admit_tool_images(with_images(vec![png.clone()]), &open());
        assert_eq!(out.images, vec![png.clone()]);
        assert_eq!(out.content, format!("`a.png` is an image\n[image attached: image/png, {} bytes]", PNG.len()));
        assert_eq!(admit_tool_images(ToolOutput::ok("x"), &open()), ToolOutput::ok("x"));
        let tool_result = Block::ToolResult {
            tool_use_id: "t".into(),
            content: String::new(),
            is_error: false,
            images: vec![png.clone(), png],
        };
        assert_eq!((image_count(&tool_result), image_bytes(&tool_result)), (2, 2 * PNG.len() as u64));
    }

    // SPEC-0001 AC53-AC55 (GRAFT-0181): one note per refusal, naming the type,
    // size and reason; the output stays a success and the run goes on.
    #[test]
    fn tool_images_past_a_check_become_text_notes() {
        let png = ToolImage::from_bytes(PNG).unwrap();
        let size = PNG.len() as u64;
        let note = |budget: &ToolImageBudget, image: &ToolImage| {
            let out = admit_tool_images(with_images(vec![image.clone()]), budget);
            assert!(out.images.is_empty() && !out.is_error, "{out:?}");
            let line = out.content.lines().last().unwrap().to_string();
            assert!(line.starts_with("[image not attached ("), "{line}");
            line
        };
        assert!(note(&ToolImageBudget::default(), &png).contains("read_images = true"));
        let text_only = ToolImageBudget { model_refusal: Some("mock/m does not accept image input".into()), ..open() };
        assert!(note(&text_only, &png).contains(&format!("image/png, {size} bytes): mock/m does not accept")));
        let lying = ToolImage { media_type: "image/png".into(), data: base64(b"<svg></svg>") };
        assert!(note(&open(), &lying).contains("not a PNG"));
        let gif_called_png = ToolImage { media_type: "image/png".into(), data: base64(b"GIF89a......") };
        assert!(note(&open(), &gif_called_png).contains("not a PNG"));
        let mut big = PNG.to_vec();
        big.resize(MAX_IMAGE_BYTES as usize + 1, 0);
        assert!(note(&open(), &ToolImage::from_bytes(&big).unwrap()).contains("5 MiB"));
        let full = ToolImageBudget { in_message: MAX_IMAGES, ..open() };
        assert!(note(&full, &png).contains("at most 20 images"));
        let heavy = ToolImageBudget { bytes: MAX_TOTAL_IMAGE_BYTES - size + 1, ..open() };
        assert!(note(&heavy, &png).contains("20 MiB"));
        // The caps count the images kept earlier in the same output.
        let room = ToolImageBudget { bytes: MAX_TOTAL_IMAGE_BYTES - size, ..open() };
        let out = admit_tool_images(with_images(vec![png.clone(), png]), &room);
        assert_eq!(out.images.len(), 1);
        assert!(
            out.content.contains("[image attached") && out.content.contains("[image not attached"),
            "{}",
            out.content
        );
    }

    /// A PNG header of `w` x `h` pixels.
    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        b.extend(w.to_be_bytes());
        b.extend(h.to_be_bytes());
        b
    }

    // Review fix C2 (iteration 337), SPEC-0001 AC82: width and height come
    // from the header of each format; anything else can't be read.
    #[test]
    fn reads_dimensions_from_image_headers() {
        assert_eq!(dimensions(&png(1200, 9000)), Some((1200, 9000)));
        assert_eq!(dimensions(b"GIF89a\x40\x01\xf0\x00"), Some((320, 240)));
        // JPEG: SOI, an APP0 segment, then SOF0 (height 480, width 640).
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x4A, 0x46];
        jpeg.extend([0xFF, 0xC0, 0x00, 0x11, 0x08, 0x01, 0xE0, 0x02, 0x80, 0x03]);
        assert_eq!(dimensions(&jpeg), Some((640, 480)));
        assert_eq!(dimensions(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0x10]), None, "no frame header");
        let mut lossy = b"RIFF\0\0\0\0WEBPVP8 \0\0\0\0\0\0\0\x9d\x01\x2a".to_vec();
        lossy.extend([0x20, 0x03, 0x58, 0x02]);
        assert_eq!(dimensions(&lossy), Some((800, 600)));
        let mut lossless = b"RIFF\0\0\0\0WEBPVP8L\0\0\0\0\x2f".to_vec();
        lossless.extend((99u32 | (49 << 14)).to_le_bytes());
        assert_eq!(dimensions(&lossless), Some((100, 50)));
        let mut extended = b"RIFF\0\0\0\0WEBPVP8X\0\0\0\0\0\0\0\0".to_vec();
        extended.extend([0x3F, 0x1F, 0x00, 0x0F, 0x27, 0x00]);
        assert_eq!(dimensions(&extended), Some((8000, 10000)));
        assert_eq!(dimensions(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"), None, "truncated");
        assert_eq!(dimensions(&png(0, 5)), None);
        assert_eq!(encoded_dimensions(&base64(&png(30, 40))), Some((30, 40)));
    }

    // Review fix C2 (iteration 337), SPEC-0001 AC82: an attached image over
    // 8000 px, of unreadable size, or over 5 MiB once base64-encoded is refused.
    #[test]
    fn refuses_images_too_large_in_pixels_or_encoded() {
        let t = Ws::new("pixels");
        std::fs::write(t.ws().join("tall.png"), png(1200, 9000)).unwrap();
        let err = load(&t.ws(), "tall.png", &|_| true).unwrap_err();
        assert!(matches!(err, ImageError::Dimensions { .. }) && err.to_string().contains("8000"), "{err}");
        std::fs::write(t.ws().join("blank.png"), b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR").unwrap();
        assert!(load(&t.ws(), "blank.png", &|_| true).unwrap_err().to_string().contains("can't be read"));
        assert_eq!(MAX_IMAGE_BYTES.div_ceil(3) * 4, MAX_IMAGE_ENCODED_BYTES, "the raw cap is 5 MiB encoded");
        let mut big = png(10, 10);
        big.resize(MAX_IMAGE_BYTES as usize + 1, 0);
        assert!(base64(&big).len() as u64 > MAX_IMAGE_ENCODED_BYTES);
        std::fs::write(t.ws().join("big.png"), &big).unwrap();
        assert!(matches!(load(&t.ws(), "big.png", &|_| true), Err(ImageError::TooLarge { .. })));
    }

    // Review fix C2 (iteration 337), SPEC-0001 AC83: a tool's image past 100
    // in the request, over 8000 px, or over 2000 px once the request holds
    // more than 20 images becomes a note.
    #[test]
    fn tool_images_past_the_request_limits_become_notes() {
        let shot = ToolImage::from_bytes(&png(2560, 1600)).unwrap();
        let small = ToolImage::from_bytes(&png(800, 600)).unwrap();
        let admit = |image: &ToolImage, in_request: usize| {
            admit_tool_images(with_images(vec![image.clone()]), &ToolImageBudget { in_request, ..open() })
        };
        assert_eq!(admit(&shot, MANY_IMAGES - 1).images.len(), 1, "the 20th may be large");
        let out = admit(&shot, MANY_IMAGES);
        assert!(out.images.is_empty() && out.content.contains("2560x1600 px") && out.content.contains("2000 px"));
        assert_eq!(admit(&small, MANY_IMAGES).images.len(), 1, "a small 21st is fine");
        let out = admit(&small, MAX_REQUEST_IMAGES);
        assert!(out.images.is_empty() && out.content.contains("at most 100 images per request"), "{}", out.content);
        let out = admit(&ToolImage::from_bytes(&png(1200, 9000)).unwrap(), 0);
        assert!(out.images.is_empty() && out.content.contains("8000 px"), "{}", out.content);
        // Two in one output: the second one is the 21st.
        let out = admit_tool_images(
            with_images(vec![shot.clone(), shot]),
            &ToolImageBudget { in_request: MANY_IMAGES - 1, ..open() },
        );
        assert_eq!(out.images.len(), 1, "{}", out.content);
    }

    fn result_with(id: &str, image: &ToolImage) -> oxgraft_seams::Message {
        oxgraft_seams::Message {
            role: oxgraft_seams::Role::User,
            content: vec![Block::ToolResult {
                tool_use_id: id.into(),
                content: "read".into(),
                is_error: false,
                images: vec![image.clone()],
            }],
        }
    }

    // Review fix C2 (iteration 337), SPEC-0001 AC84: a request whose history
    // breaks the limits names the oldest offending images in text instead of
    // sending them; the history passed in is not changed.
    #[test]
    fn requests_over_the_limits_name_old_images_in_text() {
        let shot = ToolImage::from_bytes(&png(2560, 1600)).unwrap();
        let small = ToolImage::from_bytes(&png(100, 100)).unwrap();
        // 21 large screenshots, one per turn: the oldest is named, 20 are sent.
        let history: Vec<_> = (0..21).map(|i| result_with(&format!("t{i}"), &shot)).collect();
        let (sent, named) = fit_request(history.clone());
        assert_eq!(named, 1);
        let Block::ToolResult { images, content, .. } = &sent[0].content[0] else { panic!() };
        assert!(images.is_empty() && content.contains("not sent with this request"), "{content}");
        assert!(sent[1..].iter().all(|m| m.has_tool_images()));
        assert!(history[0].has_tool_images(), "the history keeps it");
        // Small ones past 20 are fine; past 100 the oldest go.
        let many: Vec<_> = (0..101).map(|i| result_with(&format!("s{i}"), &small)).collect();
        let (sent, named) = fit_request(many.clone());
        assert_eq!(named, 1);
        assert!(!sent[0].has_tool_images() && sent[1].has_tool_images());
        assert_eq!(fit_request(many[..100].to_vec()).1, 0);
        // A user image saved before the checks, over 8000 px, is named in text.
        let tall = Block::Image { media_type: "image/png".into(), data: base64(&png(1200, 9000)) };
        let user = oxgraft_seams::Message { role: oxgraft_seams::Role::User, content: vec![Block::text("see"), tall] };
        let (sent, named) = fit_request(vec![user]);
        assert_eq!(named, 1);
        assert!(!sent[0].has_images());
        assert!(matches!(&sent[0].content[1], Block::Text { text } if text.contains("8000 px")));
        // Under every limit nothing changes.
        let ok: Vec<_> = (0..20).map(|i| result_with(&format!("k{i}"), &shot)).collect();
        assert_eq!(fit_request(ok.clone()), (ok, 0));
    }
}
