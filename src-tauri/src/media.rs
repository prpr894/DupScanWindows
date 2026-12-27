use crate::{
    model::{Control, FileItem, Kind},
    platform, video,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use image::{DynamicImage, GenericImageView, ImageReader, Limits};
use image_hasher::{HashAlg, HasherConfig};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    fs::File,
    io::{BufReader, Read},
    path::Path,
    sync::Arc,
};

const TEXT_LIMIT: u64 = 1024 * 1024;
const PREVIEW_CHARS: usize = 4096;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum Fingerprint {
    Image {
        hash: u64,
        flat: Option<[u8; 4]>,
        width: u32,
        height: u32,
    },
    Text {
        sim: u64,
        chars: u32,
        counts: Box<[u32; 32]>,
        normalized: [u8; 32],
    },
    Video([u64; 5]),
}
impl Fingerprint {
    pub fn matches(&self, kind: Kind) -> bool {
        matches!(
            (self, kind),
            (Self::Text { .. }, Kind::Text)
                | (Self::Image { .. }, Kind::Image)
                | (Self::Video(_), Kind::Video)
        )
    }
    pub fn distance(&self, other: &Self) -> u32 {
        match (self, other) {
            (Self::Image { hash: a, .. }, Self::Image { hash: b, .. })
            | (Self::Text { sim: a, .. }, Self::Text { sim: b, .. }) => (a ^ b).count_ones(),
            (Self::Video(a), Self::Video(b)) => {
                a.iter().zip(b).map(|(x, y)| (x ^ y).count_ones()).sum()
            }
            _ => unreachable!("indices are separated by file kind"),
        }
    }
    pub fn radius(&self, threshold: u8) -> u32 {
        let tolerance = 100 - u32::from(threshold);
        match self {
            Self::Image { .. } => 64 * tolerance / 100,
            Self::Video(_) => 320 * tolerance / 100,
            Self::Text { .. } if threshold == 100 => 0,
            Self::Text { chars, .. } if *chars <= 256 => 64,
            Self::Text { .. } => (16 + tolerance).min(38),
        }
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
fn normalize(bytes: &[u8]) -> Result<(String, &'static str), String> {
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    if bytes.contains(&0) {
        return Err("检测到二进制内容或不支持的编码".into());
    }
    let (text, enc) = if let Ok(text) = std::str::from_utf8(bytes) {
        (std::borrow::Cow::Borrowed(text), "UTF-8")
    } else {
        let (text, errors) = encoding_rs::GBK.decode_without_bom_handling(bytes);
        if errors {
            return Err("无法以 UTF-8 或 GBK 解码".into());
        }
        (text, "GBK")
    };
    let normalized = if !text.as_bytes().contains(&b'\r') {
        text.into_owned()
    } else {
        text.replace("\r\n", "\n").replace('\r', "\n")
    };
    Ok((normalized, enc))
}
fn read_text(file: &mut File) -> Result<(String, &'static str), String> {
    let mut data = vec![];
    file.take(TEXT_LIMIT + 1)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() as u64 > TEXT_LIMIT {
        return Err("文本超过 1 MiB 相似比对上限".into());
    }
    normalize(&data)
}

// Three-character shingles retain punctuation, CJK characters and local word order.
fn text_features(text: &str) -> (u64, u32, Box<[u32; 32]>) {
    let mut weights = [0_i32; 64];
    let mut counts = Box::new([0_u32; 32]);
    let mut window = 0_u64;
    let mut length = 0;
    for c in text.chars() {
        counts[(c as usize) % 32] += 1;
        window = ((window << 21) | c as u64) & (u64::MAX >> 1);
        length += 1;
        let mut z = window.wrapping_add(0x9e3779b97f4a7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^= z >> 31;
        for weight in &mut weights {
            *weight += if z & 1 == 0 { -1 } else { 1 };
            z >>= 1;
        }
    }
    let sim = weights
        .iter()
        .rev()
        .fold(0, |v, &w| (v << 1) | u64::from(w > 0));
    (sim, length, counts)
}

#[cfg(test)]
fn simhash(text: &str) -> (u64, u32) {
    let (sim, len, _) = text_features(text);
    (sim, len)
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
        Kind::Text => {
            let (text, _) = read_text(file)?;
            if text.is_empty() {
                return Err("文本内容为空".into());
            }
            let (sim, chars, counts) = text_features(&text);
            Ok(Fingerprint::Text {
                sim,
                chars,
                counts,
                normalized: *blake3::hash(text.as_bytes()).as_bytes(),
            })
        }
        Kind::Video => Ok(Fingerprint::Video(video::frames(
            ffmpeg.ok_or("缺少 FFmpeg")?,
            Path::new(&item.path),
            control,
        )?)),
        Kind::Other => Err("未支持的媒体类型".into()),
    }
}

/// Keep only a bounded working set of decoded texts in memory. Never put source text in SQLite.
#[derive(Default)]
pub(crate) struct TextPool {
    entries: HashMap<u32, Arc<str>>,
    order: VecDeque<u32>,
    bytes: usize,
}
impl TextPool {
    fn load(&mut self, item: &FileItem, control: &Control) -> Result<Arc<str>, String> {
        if let Some(s) = self.entries.get(&item.id) {
            return Ok(s.clone());
        }
        let mut f = platform::checked_open(item, true)?;
        let text: Arc<str> = read_text(&mut f)?.0.into();
        control.add_read_bytes(item.size);
        while self.bytes + text.len() > 32 * 1024 * 1024 {
            let Some(id) = self.order.pop_front() else {
                break;
            };
            if let Some(t) = self.entries.remove(&id) {
                self.bytes -= t.len();
            }
        }
        self.bytes += text.len();
        self.order.push_back(item.id);
        self.entries.insert(item.id, text.clone());
        Ok(text)
    }
    pub fn score(
        &mut self,
        a: (&FileItem, &Fingerprint),
        b: (&FileItem, &Fingerprint),
        threshold: u8,
        control: &Control,
    ) -> Result<f64, String> {
        match (a.1, b.1) {
            (
                Fingerprint::Text {
                    chars: x,
                    counts: cx,
                    normalized: ha,
                    ..
                },
                Fingerprint::Text {
                    chars: y,
                    counts: cy,
                    normalized: hb,
                    ..
                },
            ) => {
                if ha == hb {
                    return Ok(100.);
                }
                let longer = *x.max(y);
                let budget = longer * (100 - u32::from(threshold)) / 100;
                if threshold == 100 || x.abs_diff(*y) > budget {
                    return Ok(0.);
                }
                // One edit changes at most two character buckets. This bound cannot
                // reject a qualifying pair, and avoids disk reads for unrelated texts.
                let mut delta = 0_u64;
                for (x, y) in cx.iter().zip(cy.iter()) {
                    delta += u64::from(x.abs_diff(*y));
                    if delta > 2 * u64::from(budget) {
                        return Ok(0.);
                    }
                }
                let left = self.load(a.0, control)?;
                let right = self.load(b.0, control)?;
                crate::edit::score(&left, &right, longer, threshold, control)
            }
            (
                Fingerprint::Image { flat: Some(x), .. },
                Fingerprint::Image { flat: Some(y), .. },
            ) if x.iter().zip(y).any(|(a, b)| a.abs_diff(*b) > 48) => Ok(0.),
            (Fingerprint::Image { .. }, _) => Ok(100. - f64::from(a.1.distance(b.1)) * 100. / 64.),
            (Fingerprint::Video(_), _) => Ok(100. - f64::from(a.1.distance(b.1)) * 100. / 320.),
            _ => Err("类型不同".into()),
        }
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
            let mut decoded = normalize(&bytes);
            if cut {
                for _ in 0..3 {
                    if decoded.is_ok() {
                        break;
                    }
                    bytes.pop();
                    decoded = normalize(&bytes);
                }
            }
            let (text, enc) = decoded?;
            p.format = enc.into();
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
    #[test]
    fn canonical_text() {
        let (gbk, _, _) = encoding_rs::GBK.encode("中文\r\n第一行\r第二行");
        let utf = normalize("\u{feff}中文\n第一行\n第二行".as_bytes()).unwrap();
        assert_eq!(normalize(&gbk).unwrap().0, utf.0);
        assert!(normalize(b"\0abc").is_err());
        assert_eq!(simhash(&utf.0).1, 10);
    }
    #[test]
    fn video_metric() {
        let a = Fingerprint::Video([0; 5]);
        let b = Fingerprint::Video([u64::MAX, 0, 0, 0, 0]);
        assert_eq!(a.distance(&b), 64);
        assert_eq!(a.radius(80), 64);
    }
}
