//! Accept in-memory grayscale samples only. No file-system handles, server
//! RPC, network requests or temporary plaintext files are involved.

#[cfg(windows)]
fn recognize(width: u32, height: u32, pixels: &[u8], language: &str) -> Result<String, String> {
    use windows::{
        core::HSTRING,
        Globalization::Language,
        Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
        Media::Ocr::OcrEngine,
        Storage::Streams::DataWriter,
        Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
    };
    struct Runtime;
    impl Drop for Runtime {
        fn drop(&mut self) {
            // SAFETY: each successful initialization below is balanced on this thread.
            unsafe { RoUninitialize() };
        }
    }
    // SAFETY: this synchronous function runs on a blocking worker. No WinRT
    // object outlives the local apartment guard or crosses an await.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|_| "无法初始化本机文字识别。")?;
    let _runtime = Runtime;
    let engine = match language {
        "auto" => OcrEngine::TryCreateFromUserProfileLanguages(),
        "zh-Hans" | "en-US" => {
            let lang = Language::CreateLanguage(&HSTRING::from(language))
                .map_err(|_| "无法选择识别语言。")?;
            OcrEngine::TryCreateFromLanguage(&lang)
        }
        _ => return Err("识别语言不受支持。".into()),
    }
    .map_err(|_| "请先在 Windows 语言设置中安装对应的 OCR 语言包。")?;
    let result = (|| -> windows::core::Result<String> {
        let writer = DataWriter::new()?;
        writer.WriteBytes(pixels)?;
        let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
            &writer.DetachBuffer()?,
            BitmapPixelFormat::Gray8,
            width as i32,
            height as i32,
        )?;
        let lines = engine.RecognizeAsync(&bitmap)?.join()?.Lines()?;
        let mut text = Vec::new();
        for index in 0..lines.Size()? {
            text.push(lines.GetAt(index)?.Text()?.to_string_lossy());
        }
        Ok(text.join("\n"))
    })();
    result.map_err(|_| "本机文字识别失败，请尝试裁剪图片或切换语言。".into())
}

#[tauri::command]
pub async fn recognize_local_image(
    width: u32,
    height: u32,
    gray_base64: String,
    language: String,
) -> Result<String, String> {
    #[cfg(windows)]
    {
        use base64::{engine::general_purpose::STANDARD, Engine};
        if !(1..=3072).contains(&width)
            || !(1..=3072).contains(&height)
            || gray_base64.len() > 12 * 1024 * 1024
        {
            return Err("图片尺寸超出限制。".into());
        }
        tauri::async_runtime::spawn_blocking(move || {
            let bytes = zeroize::Zeroizing::new(
                STANDARD
                    .decode(gray_base64)
                    .map_err(|_| "无效的图片数据。")?,
            );
            if bytes.len() != (width * height) as usize {
                return Err("图片尺寸与像素数量不匹配。".into());
            }
            recognize(width, height, &bytes, &language)
        })
        .await
        .map_err(|_| "无法启动本机识别。")?
    }
    #[cfg(not(windows))]
    {
        let _ = (width, height, gray_base64, language);
        Err("此系统没有可用的文字识别引擎。".into())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine};

    #[test]
    fn validates_image_and_runs_winrt_with_a_generated_digit_sample() {
        let run = |w, h, data| {
            tauri::async_runtime::block_on(recognize_local_image(w, h, data, "auto".into()))
        };
        assert!(run(3073, 12, String::new()).is_err());
        assert!(run(25, 25, STANDARD.encode([0u8; 24])).is_err());

        // Generated monochrome "12345". The optional language pack and exact
        // recognizer output vary with Windows edition and locale.
        let glyphs = [
            [4, 12, 4, 4, 4, 4, 14],
            [14, 17, 1, 2, 4, 8, 31],
            [30, 1, 1, 14, 1, 1, 30],
            [2, 6, 10, 18, 31, 2, 2],
            [31, 16, 16, 30, 1, 1, 30],
        ];
        let mut pixels = vec![255_u8; 240 * 90];
        for (i, glyph) in glyphs.iter().enumerate() {
            for y in 0..42 {
                for x in 0..30 {
                    if glyph[y / 6] & (16 >> (x / 6)) != 0 {
                        pixels[(y + 24) * 240 + 21 + i * 42 + x] = 0;
                    }
                }
            }
        }
        match run(240, 90, STANDARD.encode(pixels)) {
            Ok(text) => println!("Windows OCR sample: {text:?}"),
            Err(err) if err.contains("语言包") => println!("Skipped OCR recognition: {err}"),
            Err(err) => panic!("WinRT OCR failed: {err}"),
        }
    }
}
