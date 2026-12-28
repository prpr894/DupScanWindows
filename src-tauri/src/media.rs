use crate::{
    edit::PreparedText,
    model::{Control, FileItem, Kind},
    platform, video,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use encoding_rs::{CoderResult, Decoder, GB18030, GBK, UTF_16BE, UTF_16LE, UTF_8};
use image::{DynamicImage, GenericImageView, ImageReader, Limits};
use image_hasher::{HashAlg, HasherConfig};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    path::Path,
    sync::Arc,
};

pub(crate) const TEXT_LIMIT: u64 = 256 * 1024 * 1024;
pub(crate) const EXACT_TEXT_MAX_CHARS: u32 = 32_768;
pub(crate) const SHORT_TEXT_MAX_CHARS: u32 = 128;
pub(crate) const MINHASH_LEN: usize = 128;
pub(crate) const HIST_BUCKETS: usize = 64;
const STREAM_CHUNK: usize = 64 * 1024;
const PREVIEW_CHARS: usize = 4096;
const POOL_LIMIT_BYTES: usize = 64 * 1024 * 1024;

const FP_TAG_IMAGE: u8 = 1;
const FP_TAG_VIDEO: u8 = 2;
const FP_TAG_TEXT: u8 = 5;

mod serde_counts {
    use super::{Arc, HIST_BUCKETS};
    use serde::{de::Error, Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(val: &[u16; HIST_BUCKETS], s: S) -> Result<S::Ok, S::Error> {
        val.as_slice().serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Arc<[u16; HIST_BUCKETS]>, D::Error> {
        let arr: [u16; HIST_BUCKETS] = Vec::<u16>::deserialize(d)?
            .try_into()
            .map_err(|_| D::Error::custom("expected 64 histogram buckets"))?;
        Ok(Arc::new(arr))
    }
}

mod serde_opt_minhash {
    use super::{Arc, MINHASH_LEN};
    use serde::{de::Error, Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(
        val: &Option<Arc<[u32; MINHASH_LEN]>>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        val.as_deref().map(|a| a.as_slice()).serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Arc<[u32; MINHASH_LEN]>>, D::Error> {
        let opt = Option::<Vec<u32>>::deserialize(d)?;
        match opt {
            None => Ok(None),
            Some(v) => {
                let arr: [u32; MINHASH_LEN] = v
                    .try_into()
                    .map_err(|_| D::Error::custom("expected 128 minhash lanes"))?;
                Ok(Some(Arc::new(arr)))
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum Fingerprint {
    Image {
        hash: u64,
        flat: Option<[u8; 4]>,
        width: u32,
        height: u32,
    },
    Text {
        chars: u32,
        normalized: [u8; 32],
        #[serde(with = "serde_counts")]
        counts: Arc<[u16; HIST_BUCKETS]>,
        #[serde(default, with = "serde_opt_minhash")]
        minhash: Option<Arc<[u32; MINHASH_LEN]>>,
    },
    Video([u64; 5]),
}

impl Fingerprint {
    pub fn matches(&self, kind: Kind) -> bool {
        match (self, kind) {
            (Self::Text { chars, minhash, .. }, Kind::Text) => {
                (1..=TEXT_LIMIT).contains(&u64::from(*chars))
                    && minhash.is_some() == (*chars > SHORT_TEXT_MAX_CHARS)
            }
            (Self::Image { .. }, Kind::Image) | (Self::Video(_), Kind::Video) => true,
            _ => false,
        }
    }
    pub fn distance(&self, other: &Self) -> u32 {
        match (self, other) {
            (Self::Image { hash: a, .. }, Self::Image { hash: b, .. }) => (a ^ b).count_ones(),
            (Self::Video(a), Self::Video(b)) => {
                a.iter().zip(b).map(|(x, y)| (x ^ y).count_ones()).sum()
            }
            _ => unreachable!("BK-tree indices are used only for images and videos"),
        }
    }
    pub fn radius(&self, threshold: u8) -> u32 {
        let tolerance = 100 - u32::from(threshold);
        match self {
            Self::Image { .. } => 64 * tolerance / 100,
            Self::Video(_) => 320 * tolerance / 100,
            Self::Text { .. } => unreachable!("text uses length and LSH indices"),
        }
    }

    /// Compact little-endian binary encoding for SQLite cache blobs. Never stores plaintext.
    pub(crate) fn to_bytes(&self) -> Vec<u8> {
        match self {
            Self::Image {
                hash,
                flat,
                width,
                height,
            } => {
                let mut out = Vec::with_capacity(22);
                out.push(FP_TAG_IMAGE);
                out.extend_from_slice(&hash.to_le_bytes());
                if let Some(rgba) = flat {
                    out.push(1);
                    out.extend_from_slice(rgba);
                } else {
                    out.push(0);
                }
                out.extend_from_slice(&width.to_le_bytes());
                out.extend_from_slice(&height.to_le_bytes());
                out
            }
            Self::Video(frames) => {
                let mut out = Vec::with_capacity(1 + 5 * 8);
                out.push(FP_TAG_VIDEO);
                for frame in frames {
                    out.extend_from_slice(&frame.to_le_bytes());
                }
                out
            }
            Self::Text {
                chars,
                normalized,
                counts,
                minhash,
            } => {
                let cap = 1
                    + 4
                    + 32
                    + HIST_BUCKETS * 2
                    + usize::from(minhash.is_some()) * MINHASH_LEN * 4;
                let mut out = Vec::with_capacity(cap);
                out.push(FP_TAG_TEXT);
                out.extend_from_slice(&chars.to_le_bytes());
                out.extend_from_slice(normalized);
                for &v in counts.iter() {
                    out.extend_from_slice(&v.to_le_bytes());
                }
                if let Some(m) = minhash {
                    for &v in m.iter() {
                        out.extend_from_slice(&v.to_le_bytes());
                    }
                }
                out
            }
        }
    }

    pub(crate) fn from_bytes(bytes: &[u8]) -> Option<Self> {
        fn take<'a>(buf: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
            if buf.len() < n {
                return None;
            }
            let (head, tail) = buf.split_at(n);
            *buf = tail;
            Some(head)
        }
        let (&tag, mut rest) = bytes.split_first()?;
        let fp = match tag {
            FP_TAG_IMAGE => {
                let hash = u64::from_le_bytes(take(&mut rest, 8)?.try_into().ok()?);
                let flat_flag = take(&mut rest, 1)?[0];
                let flat = match flat_flag {
                    0 => None,
                    1 => Some(take(&mut rest, 4)?.try_into().ok()?),
                    _ => return None,
                };
                let width = u32::from_le_bytes(take(&mut rest, 4)?.try_into().ok()?);
                let height = u32::from_le_bytes(take(&mut rest, 4)?.try_into().ok()?);
                Self::Image {
                    hash,
                    flat,
                    width,
                    height,
                }
            }
            FP_TAG_VIDEO => {
                let mut frames = [0_u64; 5];
                for slot in &mut frames {
                    *slot = u64::from_le_bytes(take(&mut rest, 8)?.try_into().ok()?);
                }
                Self::Video(frames)
            }
            FP_TAG_TEXT => {
                let chars = u32::from_le_bytes(take(&mut rest, 4)?.try_into().ok()?);
                let normalized: [u8; 32] = take(&mut rest, 32)?.try_into().ok()?;
                if !(1..=TEXT_LIMIT).contains(&u64::from(chars)) {
                    return None;
                }
                let mut counts = [0_u16; HIST_BUCKETS];
                for slot in &mut counts {
                    *slot = u16::from_le_bytes(take(&mut rest, 2)?.try_into().ok()?);
                }
                let counts = Arc::new(counts);
                let minhash = if chars > SHORT_TEXT_MAX_CHARS {
                    let mut arr = [0_u32; MINHASH_LEN];
                    for slot in &mut arr {
                        *slot = u32::from_le_bytes(take(&mut rest, 4)?.try_into().ok()?);
                    }
                    Some(Arc::new(arr))
                } else {
                    None
                };
                Self::Text {
                    chars,
                    normalized,
                    counts,
                    minhash,
                }
            }
            _ => return None,
        };
        rest.is_empty().then_some(fp)
    }
}

// A grayscale DCT cannot distinguish different solid colors reliably.
fn flat_color(img: &DynamicImage) -> Option<[u8; 4]> {
    if img.width() == 0 || img.height() == 0 {
        return None;
    }
    let origin = img.get_pixel(0, 0).0;
    for y in 0..16 {
        for x in 0..16 {
            let pixel = img
                .get_pixel(x * (img.width() - 1) / 15, y * (img.height() - 1) / 15)
                .0;
            if origin.iter().zip(pixel).any(|(a, b)| a.abs_diff(b) > 12) {
                return None;
            }
        }
    }
    Some(origin)
}

pub(crate) fn phash(img: &DynamicImage) -> u64 {
    thread_local! {
        static HASHER: image_hasher::Hasher = HasherConfig::new()
            .hash_size(8, 8)
            .hash_alg(HashAlg::Median)
            .preproc_dct()
            .to_hasher();
    }
    let hash = HASHER.with(|h| h.hash_image(img));
    u64::from_le_bytes(hash.as_bytes().try_into().expect("8 x 8 perceptual hash"))
}
fn image_limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(24_000);
    limits.max_image_height = Some(24_000);
    limits.max_alloc = Some(192 * 1024 * 1024);
    limits
}
fn reader(file: &mut File) -> Result<ImageReader<BufReader<&mut File>>, String> {
    let mut reader = ImageReader::new(BufReader::new(file))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    reader.limits(image_limits());
    Ok(reader)
}
pub(crate) fn dimensions(file: &mut File) -> (u32, u32) {
    reader(file)
        .and_then(|r| r.into_dimensions().map_err(|e| e.to_string()))
        .unwrap_or_default()
}
pub(crate) fn dimensions_from_bytes(bytes: &[u8]) -> (u32, u32) {
    let Ok(mut r) = ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format() else {
        return (0, 0);
    };
    r.limits(image_limits());
    r.into_dimensions().unwrap_or_default()
}
fn decode(file: &mut File) -> Result<(DynamicImage, String), String> {
    let r = reader(file)?;
    let format = r
        .format()
        .map(|x| format!("{x:?}").to_uppercase())
        .ok_or("图片格式损坏或无法识别")?;
    let decoded = r.decode().map_err(|e| format!("图片解码失败 · {e}"))?;
    Ok((decoded, format))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TextEncoding {
    Utf8Bom,
    Utf16LeBom,
    Utf16BeBom,
    Plain,
}

fn detect_bom(bytes: &[u8]) -> (TextEncoding, usize) {
    if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
        (TextEncoding::Utf8Bom, 3)
    } else if bytes.starts_with(&[0xff, 0xfe]) {
        (TextEncoding::Utf16LeBom, 2)
    } else if bytes.starts_with(&[0xfe, 0xff]) {
        (TextEncoding::Utf16BeBom, 2)
    } else {
        (TextEncoding::Plain, 0)
    }
}

/// Cross-chunk CRLF / CR -> LF normalizer.
struct NewlineNorm {
    prev_cr: bool,
    buf: String,
}
impl NewlineNorm {
    fn new() -> Self {
        Self {
            prev_cr: false,
            buf: String::new(),
        }
    }
    fn reset(&mut self) {
        self.prev_cr = false;
        self.buf.clear();
    }
    fn push(
        &mut self,
        text: &str,
        mut on_chunk: impl FnMut(&str) -> Result<(), String>,
    ) -> Result<(), String> {
        if text.is_empty() {
            return Ok(());
        }
        let s = if self.prev_cr {
            self.prev_cr = false;
            text.strip_prefix('\n').unwrap_or(text)
        } else {
            text
        };
        if s.is_empty() {
            return Ok(());
        }
        if !s.as_bytes().contains(&b'\r') {
            return on_chunk(s);
        }
        self.buf.clear();
        self.buf.reserve(s.len());
        let mut rest = s;
        while let Some(pos) = rest.find('\r') {
            self.buf.push_str(&rest[..pos]);
            self.buf.push('\n');
            rest = &rest[pos + 1..];
            if let Some(after_lf) = rest.strip_prefix('\n') {
                rest = after_lf;
            } else if rest.is_empty() {
                self.prev_cr = true;
            }
        }
        self.buf.push_str(rest);
        on_chunk(&self.buf)
    }
}

fn decode_with_decoder(
    decoder: &mut Decoder,
    src: &[u8],
    last: bool,
    dst: &mut String,
    mut on_text: impl FnMut(&str) -> Result<(), String>,
) -> Result<bool, String> {
    let mut offset = 0;
    loop {
        dst.clear();
        let (result, read, had_errors) = decoder.decode_to_string(&src[offset..], dst, last);
        if had_errors {
            return Ok(false);
        }
        if !dst.is_empty() {
            on_text(dst)?;
        }
        offset += read;
        match result {
            CoderResult::InputEmpty => return Ok(true),
            CoderResult::OutputFull => {
                if read == 0 && dst.is_empty() {
                    let new_cap = (dst.capacity() * 2).max(4096);
                    dst.reserve(new_cap);
                }
            }
        }
    }
}

#[inline]
fn splitmix64(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9e3779b97f4a7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
    z ^ (z >> 31)
}

#[inline]
fn bigram_bucket(a: char, b: char) -> usize {
    let h = ((a as u32).wrapping_mul(0x9e37_79b1)) ^ ((b as u32).wrapping_mul(0x85eb_ca6b));
    ((h.wrapping_mul(0xc2b2_ae35)) >> 26) as usize
}

// A bucket count is exact on the edit-distance track. On long texts store
// floor(count / scale) to keep the same 128-byte histogram without overflow.
fn count_scale(chars: u32) -> u32 {
    chars.div_ceil(u32::from(u16::MAX)).max(1)
}

/// Streaming single-pass feature accumulator: normalized BLAKE3, char count,
/// 64-bucket 2-gram histogram, and 128-lane 4-gram OPH MinHash (for > 128 chars).
struct TextFeatureBuilder {
    hasher: blake3::Hasher,
    chars: u32,
    counts: [u32; HIST_BUCKETS],
    bins: [u32; MINHASH_LEN],
    non_empty_mask: u128,
    c0: char,
    c1: char,
    c2: char,
}
impl TextFeatureBuilder {
    fn new() -> Self {
        Self {
            hasher: blake3::Hasher::new(),
            chars: 0,
            counts: [0; HIST_BUCKETS],
            bins: [u32::MAX; MINHASH_LEN],
            non_empty_mask: 0,
            c0: '\0',
            c1: '\0',
            c2: '\0',
        }
    }
    fn reset(&mut self) {
        *self = Self::new();
    }
    fn push(&mut self, chunk: &str) {
        if chunk.is_empty() {
            return;
        }
        self.hasher.update(chunk.as_bytes());
        for c in chunk.chars() {
            if self.chars > 0 {
                self.counts[bigram_bucket(self.c2, c)] += 1;
            }
            self.chars += 1;
            if self.chars >= 4 {
                let k1 = ((self.c0 as u64) << 42) | ((self.c1 as u64) << 21) | (self.c2 as u64);
                let h = splitmix64(k1 ^ splitmix64(c as u64));
                let slot = (h >> 57) as usize;
                let val = (h as u32).min(u32::MAX - 1);
                if val < self.bins[slot] {
                    self.bins[slot] = val;
                    self.non_empty_mask |= 1_u128 << slot;
                }
            }
            self.c0 = self.c1;
            self.c1 = self.c2;
            self.c2 = c;
        }
    }
    fn finish(mut self) -> Result<Fingerprint, String> {
        if self.chars == 0 {
            return Err("文本内容为空".into());
        }
        let minhash = if self.chars > SHORT_TEXT_MAX_CHARS && self.non_empty_mask != 0 {
            for i in 0..MINHASH_LEN {
                if (self.non_empty_mask & (1_u128 << i)) == 0 {
                    let mut picked = None;
                    for attempt in 0..32_u64 {
                        let probe = (splitmix64(((i as u64) << 32) ^ attempt) & 127) as usize;
                        if (self.non_empty_mask & (1_u128 << probe)) != 0 {
                            picked = Some(self.bins[probe]);
                            break;
                        }
                    }
                    self.bins[i] = picked.unwrap_or_else(|| {
                        self.bins[self.non_empty_mask.trailing_zeros() as usize]
                    });
                }
            }
            Some(Arc::new(self.bins))
        } else {
            None
        };
        let scale = count_scale(self.chars);
        let counts = Arc::new(self.counts.map(|v| (v / scale) as u16));
        Ok(Fingerprint::Text {
            chars: self.chars,
            normalized: *self.hasher.finalize().as_bytes(),
            counts,
            minhash,
        })
    }
}

/// Streams a text file from offset 0 with BOM detection (UTF-8 / UTF-16LE / UTF-16BE)
/// and fallback to GB18030 for non-UTF-8 plain text. Rejects NUL bytes in 8-bit encodings.
/// Emits `None` if resetting accumulated output on UTF-8 -> GB18030 fallback.
fn stream_text_inner(
    file: &mut File,
    control: &Control,
    mut raw_hasher: Option<&mut blake3::Hasher>,
    mut on_event: impl FnMut(Option<&str>) -> Result<(), String>,
) -> Result<&'static str, String> {
    let mut raw_buf = vec![0_u8; STREAM_CHUNK];
    let mut first_len = 0;
    while first_len < 3 {
        let n = file
            .read(&mut raw_buf[first_len..])
            .map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        control.add_read_bytes(n as u64);
        first_len += n;
        if first_len as u64 > TEXT_LIMIT {
            return Err("文本超过 256 MiB 相似比对上限".into());
        }
    }
    let (enc, skip) = detect_bom(&raw_buf[..first_len]);
    let mut norm = NewlineNorm::new();

    if matches!(enc, TextEncoding::Utf16LeBom | TextEncoding::Utf16BeBom) {
        let (encoding, label) = if enc == TextEncoding::Utf16LeBom {
            (UTF_16LE, "UTF-16LE")
        } else {
            (UTF_16BE, "UTF-16BE")
        };
        let mut decoder = encoding.new_decoder_without_bom_handling();
        let mut decode_buf = String::with_capacity(STREAM_CHUNK);
        let mut total = first_len as u64;
        if let Some(h) = raw_hasher.as_deref_mut() {
            h.update(&raw_buf[..first_len]);
        }
        let mut pending = first_len;
        let mut start = skip;
        loop {
            control.check()?;
            let eof = pending == 0;
            let src = &raw_buf[start..pending];
            let ok = decode_with_decoder(&mut decoder, src, eof, &mut decode_buf, |s| {
                norm.push(s, |c| on_event(Some(c)))
            })?;
            if !ok {
                return Err("无法以 UTF-8、UTF-16 或 GB18030 解码".into());
            }
            if eof {
                break;
            }
            start = 0;
            let n = file.read(&mut raw_buf).map_err(|e| e.to_string())?;
            if n > 0 {
                control.add_read_bytes(n as u64);
                total += n as u64;
                if total > TEXT_LIMIT {
                    return Err("文本超过 256 MiB 相似比对上限".into());
                }
                if let Some(h) = raw_hasher.as_deref_mut() {
                    h.update(&raw_buf[..n]);
                }
            }
            pending = n;
        }
        return Ok(label);
    }

    // UTF-8 (with or without BOM) via encoding_rs streaming decoder.
    // Fall back to GB18030 only if non-BOM UTF-8 fails.
    let mut decoder = UTF_8.new_decoder_without_bom_handling();
    let mut decode_buf = String::with_capacity(STREAM_CHUNK);
    let mut total = first_len as u64;
    let mut pending = first_len;
    let mut start = skip;
    let mut utf8_failed = false;

    if let Some(h) = raw_hasher.as_deref_mut() {
        h.update(&raw_buf[..first_len]);
    }

    loop {
        control.check()?;
        let src = &raw_buf[start..pending];
        if src.contains(&0) {
            return Err("检测到二进制内容或不支持的编码".into());
        }
        let eof = pending == 0;
        let ok = decode_with_decoder(&mut decoder, src, eof, &mut decode_buf, |s| {
            norm.push(s, |c| on_event(Some(c)))
        })?;
        if !ok {
            utf8_failed = true;
            break;
        }
        if eof {
            break;
        }
        start = 0;
        let n = file.read(&mut raw_buf).map_err(|e| e.to_string())?;
        if n > 0 {
            control.add_read_bytes(n as u64);
            total += n as u64;
            if total > TEXT_LIMIT {
                return Err("文本超过 256 MiB 相似比对上限".into());
            }
            if let Some(h) = raw_hasher.as_deref_mut() {
                h.update(&raw_buf[..n]);
            }
        }
        pending = n;
    }

    if !utf8_failed {
        return Ok("UTF-8");
    }
    if enc == TextEncoding::Utf8Bom {
        return Err("无法以 UTF-8、UTF-16 或 GB18030 解码".into());
    }

    // Fallback: seek back and stream-decode with GB18030 (strict superset of GBK).
    file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    norm.reset();
    on_event(None)?;
    if let Some(h) = raw_hasher.as_deref_mut() {
        *h = blake3::Hasher::new();
    }
    let mut decoder = GB18030.new_decoder_without_bom_handling();
    let mut decode_buf = String::with_capacity(STREAM_CHUNK);
    total = 0;
    loop {
        control.check()?;
        let n = file.read(&mut raw_buf).map_err(|e| e.to_string())?;
        if n > 0 {
            control.add_read_bytes(n as u64);
            total += n as u64;
            if total > TEXT_LIMIT {
                return Err("文本超过 256 MiB 相似比对上限".into());
            }
            if raw_buf[..n].contains(&0) {
                return Err("检测到二进制内容或不支持的编码".into());
            }
            if let Some(h) = raw_hasher.as_deref_mut() {
                h.update(&raw_buf[..n]);
            }
        }
        let eof = n == 0;
        let ok = decode_with_decoder(&mut decoder, &raw_buf[..n], eof, &mut decode_buf, |s| {
            norm.push(s, |c| on_event(Some(c)))
        })?;
        if !ok {
            return Err("无法以 UTF-8、UTF-16 或 GB18030 解码".into());
        }
        if eof {
            break;
        }
    }
    Ok("GB18030")
}

/// Decodes raw in-memory bytes (used for previews and small exact-dedup files).
fn normalize_bytes(bytes: &[u8]) -> Result<(String, &'static str), String> {
    let (enc, skip) = detect_bom(bytes);
    let payload = &bytes[skip..];
    let (text, label) = match enc {
        TextEncoding::Utf16LeBom => {
            let (t, errors) = UTF_16LE.decode_without_bom_handling(payload);
            if errors {
                return Err("无法以 UTF-8、UTF-16 或 GB18030 解码".into());
            }
            (t, "UTF-16LE")
        }
        TextEncoding::Utf16BeBom => {
            let (t, errors) = UTF_16BE.decode_without_bom_handling(payload);
            if errors {
                return Err("无法以 UTF-8、UTF-16 或 GB18030 解码".into());
            }
            (t, "UTF-16BE")
        }
        TextEncoding::Utf8Bom => {
            if payload.contains(&0) {
                return Err("检测到二进制内容或不支持的编码".into());
            }
            let text = std::str::from_utf8(payload)
                .map_err(|_| "无法以 UTF-8、UTF-16 或 GB18030 解码".to_string())?;
            (std::borrow::Cow::Borrowed(text), "UTF-8")
        }
        TextEncoding::Plain => {
            if payload.contains(&0) {
                return Err("检测到二进制内容或不支持的编码".into());
            }
            if let Ok(text) = std::str::from_utf8(payload) {
                (std::borrow::Cow::Borrowed(text), "UTF-8")
            } else {
                let (gbk_text, gbk_errors) = GBK.decode_without_bom_handling(payload);
                if !gbk_errors {
                    (gbk_text, "GBK")
                } else {
                    let (text, errors) = GB18030.decode_without_bom_handling(payload);
                    if errors {
                        return Err("无法以 UTF-8、UTF-16 或 GB18030 解码".into());
                    }
                    (text, "GB18030")
                }
            }
        }
    };
    let normalized = if !text.as_bytes().contains(&b'\r') {
        text.into_owned()
    } else {
        text.replace("\r\n", "\n").replace('\r', "\n")
    };
    Ok((normalized, label))
}

fn read_text_full(file: &mut File, control: &Control) -> Result<(String, &'static str), String> {
    let mut out = String::new();
    let enc = stream_text_inner(file, control, None, |ev| {
        match ev {
            None => out.clear(),
            Some(s) => out.push_str(s),
        }
        Ok(())
    })?;
    Ok((out, enc))
}

pub(crate) fn fingerprint_text_bytes(bytes: &[u8]) -> Result<Fingerprint, String> {
    let (text, _) = normalize_bytes(bytes)?;
    let mut builder = TextFeatureBuilder::new();
    builder.push(&text);
    builder.finish()
}

/// Computes a text fingerprint and optionally the raw-byte BLAKE3 digest in a single streaming pass.
pub(crate) fn fingerprint_text_stream(
    file: &mut File,
    control: &Control,
    compute_raw_hash: bool,
) -> Result<(Fingerprint, Option<[u8; 32]>), String> {
    let mut builder = TextFeatureBuilder::new();
    let mut raw_hasher = compute_raw_hash.then(blake3::Hasher::new);
    stream_text_inner(file, control, raw_hasher.as_mut(), |ev| {
        match ev {
            None => builder.reset(),
            Some(s) => builder.push(s),
        }
        Ok(())
    })?;
    let fp = builder.finish()?;
    let raw = raw_hasher.map(|h| *h.finalize().as_bytes());
    Ok((fp, raw))
}

pub(crate) fn fingerprint(
    file: &mut File,
    item: &FileItem,
    ffmpeg: Option<&Path>,
    control: &Control,
) -> Result<Fingerprint, String> {
    match item.kind {
        Kind::Image => {
            let (img, _) = decode(file)?;
            Ok(Fingerprint::Image {
                hash: phash(&img),
                flat: flat_color(&img),
                width: img.width(),
                height: img.height(),
            })
        }
        Kind::Text => Ok(fingerprint_text_stream(file, control, false)?.0),
        Kind::Video => Ok(Fingerprint::Video(video::frames(
            ffmpeg.ok_or("缺少 FFmpeg")?,
            Path::new(&item.path),
            control,
        )?)),
        Kind::Other => Err("未支持的媒体类型".into()),
    }
}

#[inline]
pub(crate) fn minhash_matches(a: &[u32; MINHASH_LEN], b: &[u32; MINHASH_LEN]) -> usize {
    a.iter().zip(b.iter()).filter(|(x, y)| x == y).count()
}

/// Normalized-text Dice similarity estimated from 128-lane 4-gram OPH MinHash.
/// Capped below 100.0 because MinHash equality is not proof of byte/char identity.
#[inline]
pub(crate) fn minhash_dice(a: &[u32; MINHASH_LEN], b: &[u32; MINHASH_LEN]) -> f64 {
    let matches = minhash_matches(a, b);
    if matches == 0 {
        return 0.;
    }
    let dice = 200.0 * matches as f64 / (MINHASH_LEN as f64 + matches as f64);
    dice.min(99.99)
}

#[inline]
pub(crate) fn max_allowed_dist(longer: u32, threshold: u8, min_score: f64) -> usize {
    let base_budget = (longer as u64) * (100 - u64::from(threshold)) / 100;
    let effective = min_score.max(f64::from(threshold));
    let tight = ((100.0 - effective + 1e-8).max(0.0) * f64::from(longer) / 100.0).floor() as u64;
    base_budget.min(tight) as usize
}

/// True lazy-eviction LRU cache of decoded `PreparedText` (never persisted to SQLite).
#[derive(Default)]
pub(crate) struct TextPool {
    entries: HashMap<u32, (Arc<PreparedText>, usize, u64)>,
    order: VecDeque<(u32, u64)>,
    bytes: usize,
    tick: u64,
}
impl TextPool {
    pub(crate) fn get_cached(&mut self, id: u32) -> Option<Arc<PreparedText>> {
        let entry = self.entries.get_mut(&id)?;
        self.tick = self.tick.wrapping_add(1);
        entry.2 = self.tick;
        let text = entry.0.clone();
        self.order.push_back((id, self.tick));
        self.compact_order();
        Some(text)
    }
    pub(crate) fn insert(&mut self, id: u32, text: Arc<PreparedText>) {
        let size = text.byte_size();
        if let Some((old, old_size, _)) = self.entries.remove(&id) {
            self.bytes = self.bytes.saturating_sub(old_size);
            drop(old);
        }
        while self.bytes + size > POOL_LIMIT_BYTES {
            let Some((victim_id, victim_tick)) = self.order.pop_front() else {
                break;
            };
            let is_live = self
                .entries
                .get(&victim_id)
                .is_some_and(|(_, _, cur_tick)| *cur_tick == victim_tick);
            if is_live {
                if let Some((_, v_size, _)) = self.entries.remove(&victim_id) {
                    self.bytes = self.bytes.saturating_sub(v_size);
                }
            }
        }
        self.tick = self.tick.wrapping_add(1);
        self.bytes += size;
        self.order.push_back((id, self.tick));
        self.entries.insert(id, (text, size, self.tick));
        self.compact_order();
    }

    fn compact_order(&mut self) {
        // Popular anchors may be read millions of times without evicting a
        // single byte. Bound stale queue entries even when the pool isn't full.
        if self.order.len() > 2 * self.entries.len() + 1024 {
            self.order.retain(|(id, tick)| {
                self.entries
                    .get(id)
                    .is_some_and(|(_, _, latest)| latest == tick)
            });
        }
    }
}

pub(crate) fn load_prepared_from_disk(
    item: &FileItem,
    control: &Control,
) -> Result<Arc<PreparedText>, String> {
    let mut f = platform::checked_open(item, true)?;
    let (raw, _) = read_text_full(&mut f, control)?;
    Ok(Arc::new(PreparedText::from_str(&raw)))
}

/// Fast metadata-only scoring (no disk I/O). Returns `Some(score)` if decided,
/// or `None` when the pair is in the exact track and needs disk-backed edit distance.
pub(crate) fn quick_score(
    a: &Fingerprint,
    b: &Fingerprint,
    threshold: u8,
    min_score: f64,
) -> Option<f64> {
    match (a, b) {
        (
            Fingerprint::Text {
                chars: x,
                normalized: ha,
                counts: cx,
                minhash: ma,
            },
            Fingerprint::Text {
                chars: y,
                normalized: hb,
                counts: cy,
                minhash: mb,
            },
        ) => {
            if ha == hb {
                return Some(100.);
            }
            if threshold == 100 {
                return Some(0.);
            }
            let longer = (*x).max(*y);
            // A prior edit score cannot tighten the length budget for Dice.
            let large = longer > EXACT_TEXT_MAX_CHARS;
            let max_dist = max_allowed_dist(longer, threshold, if large { 0. } else { min_score });
            if x.abs_diff(*y) as usize > max_dist {
                return Some(0.);
            }
            let dice = if large {
                let (Some(a), Some(b)) = (ma, mb) else {
                    return Some(0.);
                };
                let score = minhash_dice(a, b);
                if score < f64::from(threshold) {
                    return Some(0.);
                }
                Some(score)
            } else {
                if let (Some(a), Some(b)) = (ma, mb) {
                    let matches = minhash_matches(a, b);
                    if (threshold >= 85 && matches < 6) || (threshold >= 70 && matches < 3) {
                        return Some(0.);
                    }
                }
                None
            };
            // One edit changes at most four bigram counts. This also guards
            // against long repetitive texts with identical sets of shingles
            // but very different frequencies. Discount any rounding error.
            let (sx, sy) = (count_scale(*x), count_scale(*y));
            let rounding = sx.max(sy) - 1;
            let mut delta = 0_u64;
            for (&u, &v) in cx.iter().zip(cy.iter()) {
                let gap = (u32::from(u) * sx).abs_diff(u32::from(v) * sy);
                delta += u64::from(gap.saturating_sub(rounding));
                if delta > 4 * max_dist as u64 {
                    return Some(0.);
                }
            }
            dice
        }
        (Fingerprint::Image { flat: Some(x), .. }, Fingerprint::Image { flat: Some(y), .. })
            if x.iter().zip(y).any(|(u, v)| u.abs_diff(*v) > 48) =>
        {
            Some(0.)
        }
        (Fingerprint::Image { .. }, Fingerprint::Image { .. }) => {
            Some(100. - f64::from(a.distance(b)) * 100. / 64.)
        }
        (Fingerprint::Video(_), Fingerprint::Video(_)) => {
            Some(100. - f64::from(a.distance(b)) * 100. / 320.)
        }
        _ => Some(0.),
    }
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub format: String,
    pub text: Option<String>,
    pub truncated: bool,
    pub image: Option<String>,
    pub width: u32,
    pub height: u32,
}
pub fn preview(item: &FileItem) -> Result<Preview, String> {
    let mut file = platform::checked_open(item, true)?;
    let mut p = Preview::default();
    match item.kind {
        Kind::Image => {
            let (img, fmt) = decode(&mut file)?;
            p.width = img.width();
            p.height = img.height();
            p.format = fmt;
            let thumb = img.thumbnail(840, 640);
            let mut bytes = std::io::Cursor::new(Vec::new());
            thumb
                .write_to(&mut bytes, image::ImageFormat::Png)
                .map_err(|e| e.to_string())?;
            p.image = Some(format!(
                "data:image/png;base64,{}",
                STANDARD.encode(bytes.into_inner())
            ));
        }
        Kind::Text => {
            let mut bytes = Vec::new();
            file.take(32 * 1024)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            let cut = (bytes.len() as u64) < item.size;
            let (enc, _) = detect_bom(&bytes);
            if cut && matches!(enc, TextEncoding::Utf16LeBom | TextEncoding::Utf16BeBom) {
                // Align to 2-byte UTF-16 code units and drop a dangling high surrogate.
                if bytes.len() % 2 == 1 {
                    bytes.pop();
                }
                if bytes.len() >= 4 {
                    let tail = if enc == TextEncoding::Utf16LeBom {
                        u16::from_le_bytes([bytes[bytes.len() - 2], bytes[bytes.len() - 1]])
                    } else {
                        u16::from_be_bytes([bytes[bytes.len() - 2], bytes[bytes.len() - 1]])
                    };
                    if (0xD800..=0xDBFF).contains(&tail) {
                        bytes.truncate(bytes.len() - 2);
                    }
                }
            }
            // A cut UTF-8 sequence can accidentally form valid GB18030 bytes.
            // Trim only a dangling final code point before considering fallback.
            if cut && enc == TextEncoding::Plain {
                if let Err(err) = std::str::from_utf8(&bytes) {
                    if err.error_len().is_none() {
                        bytes.truncate(err.valid_up_to());
                    }
                }
            }
            let mut decoded = normalize_bytes(&bytes);
            if cut && matches!(enc, TextEncoding::Utf8Bom | TextEncoding::Plain) {
                for _ in 0..3 {
                    if decoded.is_ok() {
                        break;
                    }
                    bytes.pop();
                    decoded = normalize_bytes(&bytes);
                }
            }
            let (text, enc_label) = decoded?;
            p.format = enc_label.into();
            p.truncated = cut || text.chars().count() > PREVIEW_CHARS;
            p.text = Some(text.chars().take(PREVIEW_CHARS).collect());
        }
        _ => {
            p.format = Path::new(&item.path)
                .extension()
                .unwrap_or_default()
                .to_string_lossy()
                .to_uppercase();
        }
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn canonical_text_encodings_and_streaming_crlf() {
        let sample = "中文测试\r\n第一行\r第二行";
        let expected = "中文测试\n第一行\n第二行";
        let (gb, _, _) = GB18030.encode(sample);
        let utf = normalize_bytes(format!("\u{feff}{expected}").as_bytes()).unwrap();
        assert_eq!(utf.0, expected);
        assert_eq!(normalize_bytes(&gb).unwrap().0, expected);
        assert!(normalize_bytes(b"\0abc").is_err());

        // UTF-16LE and UTF-16BE with BOM
        let mut utf16le = vec![0xFF, 0xFE];
        for cu in sample.encode_utf16() {
            utf16le.extend_from_slice(&cu.to_le_bytes());
        }
        let mut utf16be = vec![0xFE, 0xFF];
        for cu in sample.encode_utf16() {
            utf16be.extend_from_slice(&cu.to_be_bytes());
        }
        assert_eq!(normalize_bytes(&utf16le).unwrap().0, expected);
        assert_eq!(normalize_bytes(&utf16be).unwrap().0, expected);

        // Cross 64 KiB boundary CRLF normalization
        let mut body = "a".repeat(STREAM_CHUNK - 1);
        body.push_str("\r\n尾部中文\r结尾");
        let dir = std::env::temp_dir().join(format!("dupscan-media-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("crlf.txt");
        let mut f = File::create(&path).unwrap();
        f.write_all(body.as_bytes()).unwrap();
        drop(f);
        let mut f = File::open(&path).unwrap();
        let (fp, _) = fingerprint_text_stream(&mut f, &Control::default(), false).unwrap();
        let normalized = body.replace("\r\n", "\n").replace('\r', "\n");
        let fp_mem = fingerprint_text_bytes(normalized.as_bytes()).unwrap();
        assert_eq!(fp.to_bytes(), fp_mem.to_bytes());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn long_repeated_passages_need_more_than_a_shared_set_of_shingles() {
        let a = fingerprint_text_bytes(
            format!("{}{}", "甲".repeat(100_000), "乙".repeat(500)).as_bytes(),
        )
        .unwrap();
        let b = fingerprint_text_bytes(
            format!("{}{}", "甲".repeat(500), "乙".repeat(100_000)).as_bytes(),
        )
        .unwrap();
        assert_eq!(quick_score(&a, &b, 85, 85.), Some(0.));
    }

    #[test]
    fn repeated_chars_densify_and_binary_roundtrip() {
        let rep = "啊".repeat(500);
        let fp = fingerprint_text_bytes(rep.as_bytes()).unwrap();
        let raw = fp.to_bytes();
        let restored = Fingerprint::from_bytes(&raw).unwrap();
        assert_eq!(restored.to_bytes(), raw);
        if let Fingerprint::Text { minhash, chars, .. } = restored {
            assert_eq!(chars, 500);
            let m = minhash.unwrap();
            assert!(m.iter().all(|&v| v != u32::MAX));
        } else {
            panic!("expected text fingerprint");
        }
        let img = Fingerprint::Image {
            hash: 0xDEAD_BEEF_CAFE_BABEu64,
            flat: Some([1, 2, 3, 255]),
            width: 800,
            height: 600,
        };
        assert_eq!(
            Fingerprint::from_bytes(&img.to_bytes()).unwrap().to_bytes(),
            img.to_bytes()
        );
        let vid = Fingerprint::Video([1, 2, 3, 4, 5]);
        assert_eq!(
            Fingerprint::from_bytes(&vid.to_bytes()).unwrap().to_bytes(),
            vid.to_bytes()
        );
    }

    #[test]
    fn lru_pool_retains_hot_entries() {
        let mut pool = TextPool::default();
        let chunk = "a".repeat(20 * 1024 * 1024);
        pool.insert(1, Arc::new(PreparedText::from_str(&chunk)));
        pool.insert(2, Arc::new(PreparedText::from_str(&chunk)));
        pool.insert(3, Arc::new(PreparedText::from_str(&chunk)));
        // Touch id=1 so id=2 becomes least recently used.
        for _ in 0..10_000 {
            assert!(pool.get_cached(1).is_some());
        }
        assert!(pool.order.len() <= 1030);
        pool.insert(4, Arc::new(PreparedText::from_str(&chunk)));
        assert!(pool.get_cached(1).is_some());
        assert!(pool.get_cached(2).is_none());
        assert!(pool.get_cached(3).is_some());
        assert!(pool.get_cached(4).is_some());
    }

    #[test]
    fn video_metric() {
        let a = Fingerprint::Video([0; 5]);
        let b = Fingerprint::Video([u64::MAX, 0, 0, 0, 0]);
        assert_eq!(a.distance(&b), 64);
        assert_eq!(a.radius(80), 64);
    }
}
