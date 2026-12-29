//! 3D 渲染器共用的 GLSL 方言适配。
//!
//! 着色器资产统一以桌面 GLSL 330 core 保存；Android 的 glow 后端使用 OpenGL ES
//! 3.0，必须改成 `#version 300 es` 并声明默认精度，否则驱动会在 `#version` 行直接
//! 拒绝编译。这里只做头部的等价转换，不改着色器算法；GLES 2.0 则明确失败，让调用方
//! 回退静态贴图。

use std::borrow::Cow;

use eframe::glow::{self, HasContext as _};

const DESKTOP_HEADER: &str = "#version 330 core";
const ES_HEADER: &str = "#version 300 es";
const ES_PRECISION: &str = "precision highp float;\nprecision highp int;\n";

/// 按当前 GL 上下文返回可直接编译的着色器源码。
///
/// 桌面上下文保持原样借用；GLES 3.0+ 复制并转换成 GLSL ES 300；GLES 2.0 或未知
/// 版本头返回错误，由渲染器统一走静态回退，不能把 330 shader 原样交给驱动。
pub(crate) fn source_for_context<'a>(
    gl: &glow::Context,
    source: &'a str,
) -> Result<Cow<'a, str>, String> {
    let version = gl.version();
    adapt_source(source, version.is_embedded, version.major, version.minor)
}

fn adapt_source<'a>(
    source: &'a str,
    embedded: bool,
    major: u32,
    minor: u32,
) -> Result<Cow<'a, str>, String> {
    if !embedded {
        return Ok(Cow::Borrowed(source));
    }
    if (major, minor) < (3, 0) {
        return Err(format!(
            "OpenGL ES {major}.{minor} 不支持 GLSL ES 300（3D 需要 OpenGL ES 3.0）"
        ));
    }
    if source.starts_with(ES_HEADER) {
        return Ok(Cow::Borrowed(source));
    }
    let Some(rest) = source.strip_prefix(DESKTOP_HEADER) else {
        return Err("着色器缺少 #version 330 core 头，无法适配 GLSL ES 300".to_owned());
    };
    let Some(rest) = rest
        .strip_prefix("\r\n")
        .or_else(|| rest.strip_prefix('\n'))
    else {
        return Err("#version 330 core 后缺少换行".to_owned());
    };
    let mut adapted = String::with_capacity(source.len() + ES_PRECISION.len() + 8);
    adapted.push_str(ES_HEADER);
    adapted.push('\n');
    adapted.push_str(ES_PRECISION);
    adapted.push_str(rest);
    Ok(Cow::Owned(adapted))
}

#[cfg(test)]
mod tests {
    use super::adapt_source;

    #[test]
    fn desktop_keeps_sources_unchanged() {
        let source = "#version 330 core\nvoid main() {}\n";
        let adapted = adapt_source(source, false, 4, 6).expect("desktop 应直接借用");
        assert!(matches!(adapted, std::borrow::Cow::Borrowed(_)));
        assert_eq!(adapted.as_ref(), source);
    }

    #[test]
    fn gles3_gets_es300_header_and_precision() {
        let source = "#version 330 core\r\nvoid main() {}\r\n";
        let adapted = adapt_source(source, true, 3, 2).expect("GLES 3.2 应可适配");
        assert_eq!(
            adapted.as_ref(),
            "#version 300 es\nprecision highp float;\nprecision highp int;\nvoid main() {}\r\n"
        );
    }

    #[test]
    fn gles2_is_rejected_for_static_fallback() {
        let source = "#version 330 core\nvoid main() {}\n";
        let error = adapt_source(source, true, 2, 0).expect_err("GLES 2.0 必须拒绝");
        assert!(error.contains("OpenGL ES 2.0"));
    }
}
