//! .tgs（gzip 后的 Lottie JSON）与 .json 的统一解码。

use std::io::Read;

use crate::{AnimError, Result};

/// 返回 (Lottie JSON 字节, 是否来自 gzip/tgs)。
pub fn from_bytes(raw: &[u8]) -> Result<(Vec<u8>, bool)> {
    if raw.starts_with(&[0x1f, 0x8b]) {
        let mut decoder = flate2::read::GzDecoder::new(raw);
        let mut out = Vec::new();
        decoder
            .read_to_end(&mut out)
            .map_err(|e| AnimError::Decode(format!("gzip 解压失败: {e}")))?;
        if out.is_empty() {
            return Err(AnimError::Decode("gzip 解压结果为空".into()));
        }
        Ok((out, true))
    } else {
        Ok((raw.to_vec(), false))
    }
}
