//! Shared native and HTTP login policy. The challenge answer never crosses the IPC boundary.
use std::{
    collections::VecDeque,
    io::Cursor,
    sync::LazyLock,
    time::{Duration, Instant},
};

use base64::{engine::general_purpose::STANDARD, Engine};
use image::{ImageFormat, Rgb, RgbImage};
use rand::{
    rngs::{OsRng, StdRng},
    Rng, SeedableRng,
};
use regex::RegexSet;
use serde::Serialize;
use specta::Type;

use crate::{AppError, AppResult};

/// Use the same categories as the browser. Whitespace and arbitrary non-Latin
/// characters are allowed, but don't count towards the punctuation requirement.
pub fn validate_password(value: &str) -> AppResult<()> {
    static CLASSES: LazyLock<RegexSet> = LazyLock::new(|| {
        RegexSet::new([r"\p{Lu}", r"\p{Ll}", r"\p{Nd}", r"[\p{P}[:punct:]]"])
            .expect("fixed password patterns")
    });
    if value.chars().count() < 12 || CLASSES.matches(value).into_iter().count() < 3 {
        return Err(AppError::InvalidInput(
            "密码至少 12 个字符，包含大写字母、小写字母、数字、标点中的至少三类。".into(),
        ));
    }
    Ok(())
}

#[derive(Serialize, Type)]
pub struct CaptchaChallenge {
    pub id: String,
    pub image: String,
}

const LIFETIME: Duration = Duration::from_secs(120);

#[derive(Default)]
pub struct CaptchaStore {
    pending: VecDeque<(String, u8, Instant)>,
}

impl CaptchaStore {
    pub fn issue(&mut self) -> AppResult<CaptchaChallenge> {
        while self.pending.len() >= 512
            || self
                .pending
                .front()
                .is_some_and(|v| v.2.elapsed() >= LIFETIME)
        {
            self.pending.pop_front();
        }
        let (a, b) = (OsRng.gen_range(10u8..=49), OsRng.gen_range(10u8..=49));
        let id = crate::new_id();
        let image = draw(&format!("{a}+{b}"))?;
        self.pending.push_back((id.clone(), a + b, Instant::now()));
        Ok(CaptchaChallenge { id, image })
    }

    pub fn verify(&mut self, id: &str, answer: &str) -> bool {
        let Some(pos) = self.pending.iter().position(|v| v.0 == id) else {
            return false;
        };
        let Some((_, expected, issued)) = self.pending.remove(pos) else {
            return false;
        };
        issued.elapsed() < LIFETIME && answer.trim() == expected.to_string()
    }
}

// Compact 5x7 bitmap glyphs keep the image identical on platforms without fonts.
const GLYPHS: [[u8; 7]; 11] = [
    [14, 17, 19, 21, 25, 17, 14],
    [4, 12, 4, 4, 4, 4, 14],
    [14, 17, 1, 2, 4, 8, 31],
    [30, 1, 1, 14, 1, 1, 30],
    [2, 6, 10, 18, 31, 2, 2],
    [31, 16, 16, 30, 1, 1, 30],
    [6, 8, 16, 30, 17, 17, 14],
    [31, 1, 2, 4, 8, 8, 8],
    [14, 17, 17, 14, 17, 17, 14],
    [14, 17, 17, 15, 1, 2, 12],
    [0, 4, 4, 31, 4, 4, 0],
];

fn draw(formula: &str) -> AppResult<String> {
    let mut rng = StdRng::from_entropy();
    let mut img = RgbImage::from_pixel(176, 56, Rgb([239, 246, 255]));
    for (i, ch) in formula.bytes().enumerate() {
        let glyph = GLYPHS[if ch == b'+' { 10 } else { (ch - b'0') as usize }];
        let left = 10 + i as u32 * 33 + rng.gen_range(0..=3);
        let top = rng.gen_range(6..=13);
        let tilt = rng.gen_range(-3i32..=3);
        let color = Rgb([
            rng.gen_range(10..70),
            rng.gen_range(32..90),
            rng.gen_range(90..145),
        ]);
        for row in 0..35 {
            let skew = ((row as i32 - 17) * tilt / 17 + 3) as u32;
            for col in 0..25 {
                if glyph[row as usize / 5] & (16 >> (col / 5)) != 0 {
                    img.put_pixel(left + col + skew, top + row, color);
                }
            }
        }
    }
    for _ in 0..4 {
        let phase = rng.gen_range(0.0f32..std::f32::consts::TAU);
        let center = rng.gen_range(12..44) as f32;
        for x in 0..img.width() {
            let y = center + 10.0 * (x as f32 / 16.0 + phase).sin();
            img.put_pixel(x, y as u32, Rgb([84, 153, 188]));
        }
    }
    for _ in 0..300 {
        img.put_pixel(
            rng.gen_range(0..176),
            rng.gen_range(0..56),
            Rgb([116, 153, 191]),
        );
    }
    let mut png = Cursor::new(Vec::new());
    img.write_to(&mut png, ImageFormat::Png)
        .map_err(|e| AppError::IoError(e.to_string()))?;
    Ok(format!(
        "data:image/png;base64,{}",
        STANDARD.encode(png.into_inner())
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn password_policy() {
        for value in [
            "Abcdefghij12",
            "ABCDEF01234!",
            "abcdefghijk。1",
            "Abcdefghijk@",
        ] {
            validate_password(value).unwrap();
        }
        for value in [
            "Abcd12345!",
            "Abcdefghijkl",
            "abcdef   123",
            "123456789abc中文",
        ] {
            assert!(validate_password(value).is_err());
        }
    }
    #[test]
    fn challenge_is_one_use_on_success_and_failure_and_expires() {
        let mut store = CaptchaStore::default();
        let c = store.issue().unwrap();
        let value = store.pending[0].1.to_string();
        assert!(c.image.starts_with("data:image/png;base64,iVBOR"));
        assert!(store.verify(&c.id, &value));
        assert!(!store.verify(&c.id, &value));
        let c = store.issue().unwrap();
        let value = store.pending[0].1.to_string();
        assert!(!store.verify(&c.id, "999"));
        assert!(!store.verify(&c.id, &value));
        let c = store.issue().unwrap();
        let value = store.pending[0].1.to_string();
        store.pending[0].2 -= LIFETIME;
        assert!(!store.verify(&c.id, &value));
    }
}
