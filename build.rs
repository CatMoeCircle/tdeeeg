//! 构建脚本：
//! 1. 从项目根目录 `.env` 读取 TDLib API 凭据（唯一出处），编译期注入。
//!    运行时使用编译期注入的凭据；进程环境变量只做显式的 CI 覆盖。
//! 2. 把 tdjson 动态库铺到 `<profile>/bin/`：**只从** packaging/bin/<platform>/ 取
//!    （TDLib 由使用者自己放到那里），`cargo run` 即可。
//! 3. Windows 应用图标 + FFmpeg 软解兜底。
//! 4. TDLib 的 TL 类型层：解析 assets/td_api.tl 只生成 typed 声明层，并审查
//!    src 里所有 "@type" 字面量——写错的类型直接让构建失败；同时把 schema 版本编进
//!    TD_SCHEMA_VERSION，供启动期与 TDLib 实际版本比对。

use std::path::{Path, PathBuf};

#[path = "build_support/td_api.rs"]
mod td_api_gen;

fn main() {
    println!("cargo:rerun-if-changed=assets/app/icon.ico");
    embed_tdlib_credentials();
    stage_tdjson();
    stage_assets();
    generate_td_api_types();

    // Windows 主线程默认栈只有 1MB（Linux/macOS 默认 8MB）。TDLib 声明层
    // serde 反序列化单层就有几十~上百 KB 栈帧，handle_update / 合并键解析
    // 在冷启动恢复期需要较深的调用栈。这里把 Windows 主线程栈抬到 8MB，
    // 和另外两个平台默认值对齐：只是虚拟内存预留、按需提交，不增加正常运行的物理内存占用。
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }

    // Android：FFmpeg 的 MediaCodec 解码器直接调 NDK 的 AMediaCodec / AMediaFormat，
    // 这些符号在 libmediandk.so 里（不是 libandroid.so）。静态链接 libavcodec 时
    // 它不会自动带进来，缺了会在 dlopen 阶段报
    //   cannot locate symbol "AMediaFormat_delete" referenced by libtdeeeg_lib.so
    // 然后整个 .so 加载失败、Activity 起不来。这里显式把它加进 DT_NEEDED。
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        // FFmpeg avfilter：ASS 字幕直接走独立 libass.so，但保调变速 atempo 属于
        // libavfilter，由 packaging/ffmpeg/build-android.sh 随其余 FFmpeg 静态库编译。
        println!("cargo:rustc-link-lib=static=avfilter");
        println!("cargo:rustc-link-lib=dylib=mediandk");
        // 安卓 ASS 字幕走独立的 libass.so（libass-android 0.5.1 预构建，打包脚本
        // 自动铺到 packaging/bin/android-<abi>/）。直接链接动态库，运行时不 dlopen；
        // 链接搜索路径按目标架构映射到 APK 对应 ABI 目录。
        let abi = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
            Ok("aarch64") => "arm64-v8a",
            Ok("arm") => "armeabi-v7a",
            Ok("x86_64") => "x86_64",
            Ok("x86") => "x86",
            _ => "arm64-v8a",
        };
        let libass_dir = manifest_dir()
            .join("packaging/bin")
            .join(format!("android-{abi}"));
        println!("cargo:rustc-link-search=native={}", libass_dir.display());
        println!("cargo:rustc-link-lib=dylib=ass");
        // libass.so 内部 NEEDED 了系统 libz；静态链接主库时显式补上传递依赖。
        println!("cargo:rustc-link-lib=dylib=z");
        // Android 视频贴纸走静态链接的 FFmpeg（libvpx-vp9 解 VP9 alpha），
        // libavcodec.a 的 libvpx_vp9 解码器依赖同目录的 libvpx.a。FFmpeg 构建脚本
        // packaging/ffmpeg/build-android.sh 会把 libvpx.a 一起装进 FFMPEG_DIR/lib；
        // 这里显式链接，静态库之间的传递依赖不会被链接器自动拉进来。
        println!("cargo:rustc-link-lib=static=vpx");
        println!("cargo:rustc-link-lib=dylib=m");
    }

    // Linux / macOS：ASS 字幕与 Windows 使用同一套 avfilter 内置 libass（ass 滤镜）。
    // Cargo.toml 的 host 目标依赖已启用 ffmpeg-sys-next 的 avfilter feature：
    // packaging/ffmpeg/build-host.sh 用 --enable-avfilter --enable-libass 把
    // libavfilter.a 等静态库编进 FFMPEG_DIR/lib。静态 libavfilter.a 自身还引用系统
    // libass（动态库 libass.so / libass.dylib）及其依赖；这里通过 pkg-config 取正确
    // 的库路径与 -l 参数（macOS Homebrew 前缀通常不在默认搜索路径）。
    // 理论接入：尚未在 Linux / macOS 实际构建或运行验证。
    if matches!(
        std::env::var("CARGO_CFG_TARGET_OS").as_deref(),
        Ok("linux") | Ok("macos")
    ) {
        probe_system_libass();
    }

    // 只有 Windows **目标**才需要图标资源和 FFmpeg 运行时 DLL。这里按目标 OS 判断而不是
    // `#[cfg(windows)]`（那是构建脚本自己的宿主 OS）：在 Windows 上交叉 check
    // Linux / macOS 目标时，rc.exe 和 DLL 铺设都不该执行。
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    #[cfg(windows)]
    {
        // Windows 的 ASS 字幕走 FFmpeg avfilter 里的 libass（ass 滤镜）：libass 在
        // avfilter DLL 内部，不单独导出 ass_* 符号，所以由这里显式链接 avfilter。
        // Android 直接链接独立的 libass.so（见上）；Linux / macOS 走同一套 avfilter 内置
        // libass（见上方 host 目标分支；理论接入，未验证）。
        println!("cargo:rustc-link-lib=avfilter");

        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/app/icon.ico");
        // 版本资源：winresource 的默认值来自 Cargo 包名（tdeeeg），而资源管理器
        // 「描述」列、文件属性面板、以及系统媒体面板在找不到 Start Menu 快捷方式时
        // 回退用的应用名都取这些字段，所以统一成产品名 tdeeeg。
        res.set("FileDescription", "tdeeeg");
        res.set("ProductName", "tdeeeg");
        res.set("CompanyName", "CatMoeCircle");
        res.set("OriginalFilename", "tdeeeg.exe");
        // 需要 Windows SDK 的 rc.exe；没有时给出明确报错而不是静默丢掉图标。
        res.compile()
            .expect("编译 Windows 图标资源失败：需要 Windows SDK（rc.exe）");

        stage_ffmpeg_runtime_dlls();
        stage_webview2_loader();
    }
}

/// Linux / macOS 目标：用 pkg-config 找到系统 libass 的链接参数（-L/-lass 及其依赖）。
/// 只在 Linux / macOS 宿主机构建时编译（pkg-config crate 是这两个目标的 build-dependency）；
/// 在这两个平台上原生构建时宿主 OS 与目标 OS 一致。Windows 宿主机交叉检查其它目标时是空实现。
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn probe_system_libass() {
    // 动态链接系统 libass（LGPL 组件作为独立动态库分发，不静态并入本程序）；
    // 静态 avfilter.a 只引用其 C API 符号。pkg-config 成功时已打印 -L 与 -lass。
    if let Err(error) = pkg_config::Config::new().probe("libass") {
        println!(
            "cargo:warning=未找到系统 libass（pkg-config libass 失败）：{error}；Linux 请安装 libass-dev 与 pkg-config，macOS 请安装 libass 与 pkg-config（Homebrew）；ASS 字幕（avfilter 内置 libass）会在链接时失败，直到提供系统 libass"
        );
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn probe_system_libass() {}

fn manifest_dir() -> PathBuf {
    PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
}

/// 从 `OUT_DIR` 找出当前 profile 的输出目录（`target/<profile>`）。
///
/// Cargo 构建脚本目录布局随版本变化：旧版为
/// `target/<profile>/build/<pkg>-<hash>/out`，Cargo 1.100 起为
/// `target/<profile>/build/<pkg>/<hash>/out`。不能写死 `nth(3)`；向上找到
/// `build` 目录，它的父目录才是 profile 目录。
fn profile_dir_from_out(out: &Path) -> Option<&Path> {
    out.ancestors()
        .find(|ancestor| ancestor.file_name().is_some_and(|name| name == "build"))
        .and_then(Path::parent)
}

/// 把 API 凭据编进二进制：**只读项目根目录的 `.env`**（凭据的唯一指定位置）；
/// 进程环境变量只作为显式的 CI 注入覆盖。
/// 缺凭据不阻断构建：启动后仍可在登录设置里填写，开屏会展示明确错误。
fn embed_tdlib_credentials() {
    let manifest = manifest_dir();
    let candidates = [manifest.join(".env")];
    for path in &candidates {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    println!("cargo:rerun-if-env-changed=TG_API_ID");
    println!("cargo:rerun-if-env-changed=TG_API_HASH");

    let mut api_id = String::new();
    let mut api_hash = String::new();
    for path in &candidates {
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value
                .trim()
                .trim_matches(|c| c == '"' || c == '\'')
                .to_owned();
            match key.trim() {
                "TG_API_ID" if api_id.is_empty() => api_id = value,
                "TG_API_HASH" if api_hash.is_empty() => api_hash = value,
                _ => {}
            }
        }
        if !api_id.is_empty() && !api_hash.is_empty() {
            break;
        }
    }
    if api_id.is_empty() {
        api_id = std::env::var("TG_API_ID").unwrap_or_default();
    }
    if api_hash.is_empty() {
        api_hash = std::env::var("TG_API_HASH").unwrap_or_default();
    }

    println!("cargo:rustc-env=TD_BUILTIN_API_ID={api_id}");
    println!("cargo:rustc-env=TD_BUILTIN_API_HASH={api_hash}");
    if api_id.is_empty() || api_hash.is_empty() {
        println!(
            "cargo:warning=未找到 TDLib API 凭据：把 TG_API_ID/TG_API_HASH 写进 .env，或在登录设置里填写后重试"
        );
    }
}

/// 把仓库 `assets/` 铺到 `<profile>/assets/`：资源不编进二进制，运行时按
/// `<exe>/assets/…` 查找（见 `src/assets.rs`）。
///
/// `cargo run` 的 exe 就在 `target/<profile>/`，铺一份过去开发时就能直接跑；发布包由
/// `packaging/` 的脚本拷同一份目录。只拷新增 / 大小变了的文件：build script 每次构建都跑，
/// 没必要重复搬 15 MB。
fn stage_assets() {
    let source = manifest_dir().join("assets");
    println!("cargo:rerun-if-changed=assets");
    if !source.is_dir() {
        println!("cargo:warning=缺少 assets 目录：{}", source.display());
        return;
    }
    let Ok(out) = std::env::var("OUT_DIR") else {
        return;
    };
    let Some(profile_dir) = profile_dir_from_out(Path::new(&out)) else {
        return;
    };
    if let Err(e) = copy_assets_tree(&source, &profile_dir.join("assets")) {
        println!(
            "cargo:warning=铺 assets/ 到 {} 失败：{e}",
            profile_dir.display()
        );
    }
}

/// 递归拷贝资源目录（大小一致就跳过，见 [stage_assets]）。
fn copy_assets_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        let target = to.join(entry.file_name());
        if meta.is_dir() {
            copy_assets_tree(&entry.path(), &target)?;
            continue;
        }
        if let Ok(existing) = target.metadata() {
            if existing.len() == meta.len() {
                continue;
            }
        }
        std::fs::copy(entry.path(), &target)?;
    }
    Ok(())
}

/// TDLib 的 TL 类型层：解析 assets/td_api.tl，只生成 typed 声明层（出站序列化用），
/// 并审查 src 里所有 "@type": "…" 字面量。
///
/// 这是「构建前对 tdlib 做类型判断」的地方：任何一条写错的 @type（构造器改名、
/// 打错字、用了别的版本才有的类型）都会让构建直接失败，并给出文件、行号与最接近的
/// 正确名字（例如把 starTransactionDirectionIncoming 指到 transactionDirectionIncoming）。
///
/// 不生成运行期 schema 表：版本一致性由构建期字面量审查 + 启动期
/// TD_SCHEMA_VERSION 校验保证。换 TDLib 版本只要替换 assets/td_api.tl 再
/// cargo build：对不上的地方会全部列出来。
fn generate_td_api_types() {
    let manifest = manifest_dir();
    let schema_path = manifest.join("assets/td_api.tl");
    println!("cargo:rerun-if-changed={}", schema_path.display());
    println!("cargo:rerun-if-changed=build_support/td_api.rs");

    let text = std::fs::read_to_string(&schema_path).unwrap_or_else(|e| {
        panic!(
            "读不到 {}：{e}\n请把对应 TDLib 版本的 td_api.tl 放到 assets/ 下",
            schema_path.display()
        )
    });
    let schema = td_api_gen::Schema::parse(&text);
    if schema.defs.is_empty() {
        panic!("{} 里没有解析出任何 TL 定义", schema_path.display());
    }
    schema.self_check();
    // 把 schema 版本编进二进制：启动期与 TDLib 实际版本比对，不一致时明确报错
    // （声明层没有 unknown 运行期兜底）。
    println!(
        "cargo:rustc-env=TD_SCHEMA_VERSION={}",
        td_api_gen::SCHEMA_VERSION
    );

    // 声明层与 schema 同步：生成器输出必须与仓库里的 td_api.d.rs 一致
    // （忽略空白差异，容忍 rustfmt 重新排版；内容不一致就让构建失败）。
    //
    // 引导例外：改了生成器之后，build script 会先于 gen-td-api 运行，此时文件
    // 必然是旧的，校验会挡住生成。只有 cargo run --bin gen-td-api 需要设
    // TD_GEN_TD_API=1 放行（正常构建不要设）。
    let typed_path = manifest.join("src/tdlib/api/td_api.d.rs");
    println!("cargo:rerun-if-changed={}", typed_path.display());
    let generated = schema.typed_module_rs();
    if std::env::var_os("TD_GEN_TD_API").is_none() {
        let checked_in = std::fs::read_to_string(&typed_path).unwrap_or_default();
        if squash_whitespace(&checked_in) != squash_whitespace(&generated) {
            panic!(
                "src/tdlib/api/td_api.d.rs 与 assets/td_api.tl 不同步：\n  \
                 声明层是生成物，不要手改；运行 cargo run --bin gen-td-api 重新生成"
            );
        }
    }

    // 源码审查：剩余的 @type 字面量必须是 td_api.tl 里真实存在的类型。
    let problems = td_api_gen::check_type_literals(&manifest.join("src"), &schema);
    if !problems.is_empty() {
        panic!(
            "src 里有 {} 个 @type 在 assets/td_api.tl 里不存在（TDLib 会回 400 Unknown class）：\n  {}",
            problems.len(),
            problems.join("\n  ")
        );
    }
    let functions = schema.defs.iter().filter(|def| def.is_function).count();
    let remaining: usize = td_api_gen::count_type_literals(&manifest.join("src"))
        .iter()
        .map(|(_, count)| count)
        .sum();
    println!(
        "TDLib schema {}：{} 条定义（{} 函数 / {} 类型），声明层已同步；仍有 {remaining} 处 json! @type 字面量待迁移（typed API 见 docs/tdlib-typed-api.md）",
        td_api_gen::SCHEMA_VERSION,
        schema.defs.len(),
        functions,
        schema.defs.len() - functions
    );
}

/// 去掉所有空白后比较，避免 rustfmt 排版差异导致误报。
fn squash_whitespace(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_whitespace()).collect()
}

/// 把 tdjson 动态库拷到 `<profile>/bin/`，运行时由 paths::native_file 找到。
///
/// **只认项目内的指定位置** `packaging/bin/<platform>/<lib>`（TDLib 由使用者自己放进来）。
/// 缺了只告警，不阻断构建。
fn stage_tdjson() {
    let manifest = manifest_dir();
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let lib = match target_os.as_str() {
        "windows" => "tdjson.dll",
        "macos" => "libtdjson.dylib",
        _ => "libtdjson.so",
    };
    let platform = match (target_os.as_str(), target_arch.as_str()) {
        ("windows", "aarch64") => "windows-arm64",
        ("windows", _) => "windows-x64",
        ("macos", "aarch64") => "macos-arm64",
        ("macos", _) => "macos-x64",
        ("android", "aarch64") => "android-arm64-v8a",
        ("android", "arm") => "android-armeabi-v7a",
        ("android", "x86_64") => "android-x86_64",
        ("android", "x86") => "android-x86",
        (_, "aarch64") => "linux-aarch64",
        _ => "linux-x86_64",
    };
    let candidates = [manifest.join("packaging/bin").join(platform).join(lib)];
    for path in &candidates {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    let Some(source) = candidates.iter().find(|path| path.is_file()) else {
        println!(
            "cargo:warning=未找到 {lib}：请自己把它放到 packaging/bin/{platform}/（TDLib 由使用者提供，脚本不去别处找）"
        );
        return;
    };

    let Ok(out) = std::env::var("OUT_DIR") else {
        return;
    };
    let Some(profile_dir) = profile_dir_from_out(Path::new(&out)) else {
        return;
    };
    let dest = profile_dir.join("bin").join(lib);
    if dest.is_file() {
        if let (Ok(a), Ok(b)) = (dest.metadata(), source.metadata()) {
            if a.len() == b.len() {
                return;
            }
        }
    }
    let Some(parent) = dest.parent() else {
        return;
    };
    if let Err(e) = std::fs::create_dir_all(parent) {
        println!("cargo:warning=创建 {} 失败：{e}", parent.display());
        return;
    }
    if let Err(e) = std::fs::copy(source, &dest) {
        println!("cargo:warning=拷贝 {lib} 到 bin/ 失败：{e}");
    }
}

/// WebView2Loader.dll 收集（只在真的需要 DLL 的构建里做事）。
///
/// MSVC 工具链下 webview2-com-sys 用 WebView2LoaderStatic 静态链接，发布包不需要
/// WebView2Loader.dll，这里直接返回；GNU 工具链链接的是 WebView2Loader.dll 导入库，
/// 运行期必须有 DLL —— 从 cargo registry 里 webview2-com-sys 的预编译目录拷到
/// <profile>/ 与 <profile>/bin/（和 tdjson 一样由 src/paths.rs 的查找顺序兜住）。
#[cfg(windows)]
fn stage_webview2_loader() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "msvc" {
        // 静态链接 WebView2LoaderStatic：不需要运行时 DLL。
        return;
    }
    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86") => "x86",
        _ => "x64",
    };
    let mut candidates: Vec<PathBuf> = Vec::new();
    // 1) OUT_DIR 上溯到 target/<profile>/build，找 webview2-com-sys-*/out/<arch>/WebView2Loader.dll
    if let Ok(out) = std::env::var("OUT_DIR") {
        let out = PathBuf::from(out);
        for ancestor in out.ancestors() {
            if ancestor.file_name().and_then(|n| n.to_str()) == Some("build") {
                if let Ok(dirs) = std::fs::read_dir(ancestor) {
                    for entry in dirs.flatten() {
                        let name = entry.file_name();
                        let name = name.to_string_lossy();
                        if name.starts_with("webview2-com-sys-") {
                            candidates.push(
                                entry
                                    .path()
                                    .join("out")
                                    .join(arch)
                                    .join("WebView2Loader.dll"),
                            );
                        }
                    }
                }
                break;
            }
        }
    }
    // 2) cargo registry 源码目录（crate 包内自带 x64/arm64/x86 的 DLL）
    let cargo_home = std::env::var("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|_| std::env::var("USERPROFILE").map(|home| PathBuf::from(home).join(".cargo")))
        .unwrap_or_default();
    let registry_src = cargo_home.join("registry").join("src");
    if let Ok(registries) = std::fs::read_dir(&registry_src) {
        for registry in registries.flatten() {
            if let Ok(crates) = std::fs::read_dir(registry.path()) {
                for krate in crates.flatten() {
                    let name = krate.file_name();
                    let name = name.to_string_lossy();
                    if name.starts_with("webview2-com-sys-") {
                        candidates.push(krate.path().join(arch).join("WebView2Loader.dll"));
                    }
                }
            }
        }
    }
    let Some(source) = candidates.iter().find(|path| path.is_file()) else {
        println!(
            "cargo:warning=GNU 构建需要 WebView2Loader.dll，但 cargo registry 里没找到（Mini App 将不可用）"
        );
        return;
    };
    let Ok(out) = std::env::var("OUT_DIR") else {
        return;
    };
    let Some(profile_dir) = profile_dir_from_out(Path::new(&out)) else {
        return;
    };
    for dest in [
        profile_dir.join("WebView2Loader.dll"),
        profile_dir.join("bin").join("WebView2Loader.dll"),
    ] {
        if let Some(parent) = dest.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(error) = std::fs::copy(source, &dest) {
            println!(
                "cargo:warning=拷贝 WebView2Loader.dll 到 {} 失败：{error}",
                dest.display()
            );
        }
    }
}

/// 把 FFmpeg 运行时 DLL（avcodec-63.dll / avformat-63.dll / avfilter-12.dll /
/// avutil-61.dll / swresample-7.dll / swscale-10.dll）铺到 `<profile>/`，也就是
/// `cargo run` 的 exe 旁边。
///
/// 这些库是 exe 的启动期导入表依赖（Windows 加载器进 main 之前就要找到它们），
/// `src/paths.rs::prepare_dll_search` 的 `SetDllDirectoryW(bin)` 来不及；`cargo run`
/// 与 `cargo test` 都会把 `<profile>/` 放进子进程 PATH，所以铺到这里后不用手工改
/// PATH，也不用把 FFmpeg 装进系统目录。来源只认 `FFMPEG_DIR/bin`（Cargo 配置或
/// 外部环境变量给的 FFmpeg 开发包）。缺了只告警，不阻断构建。
#[cfg(windows)]
fn stage_ffmpeg_runtime_dlls() {
    println!("cargo:rerun-if-env-changed=FFMPEG_DIR");
    let Ok(ffmpeg_dir) = std::env::var("FFMPEG_DIR") else {
        println!(
            "cargo:warning=未设置 FFMPEG_DIR，跳过 FFmpeg 运行时 DLL 铺设（cargo run 启动时会找不到 avcodec-*.dll）"
        );
        return;
    };
    let bin = PathBuf::from(ffmpeg_dir).join("bin");
    println!("cargo:rerun-if-changed={}", bin.display());
    let Ok(entries) = std::fs::read_dir(&bin) else {
        println!(
            "cargo:warning=读不到 {}：无法把 FFmpeg 运行时 DLL 铺到 exe 旁边",
            bin.display()
        );
        return;
    };
    let Ok(out) = std::env::var("OUT_DIR") else {
        return;
    };
    let Some(profile_dir) = profile_dir_from_out(Path::new(&out)) else {
        return;
    };
    // 只铺 exe 真正链接的 6 个库；avfilter（内含 ASS 字幕用的 libass）参与字幕渲染，
    // avdevice / postproc 没链接，不搬。
    // 版本号跟着 FFmpeg 走（avcodec-63 → 64），所以按前缀找而不是写死文件名。
    const LINKED: [&str; 6] = [
        "avcodec-",
        "avformat-",
        "avfilter-",
        "avutil-",
        "swresample-",
        "swscale-",
    ];
    let mut sources: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                return false;
            };
            let lower = name.to_ascii_lowercase();
            lower.ends_with(".dll") && LINKED.iter().any(|prefix| lower.starts_with(prefix))
        })
        .filter(|path| path.is_file())
        .collect();
    sources.sort();
    if sources.is_empty() {
        println!(
            "cargo:warning={} 下没有 avcodec-*/avformat-*/avfilter-*/avutil-*/swresample-*/swscale-* DLL：cargo run 启动时会缺库",
            bin.display()
        );
        return;
    }
    for source in &sources {
        let Some(name) = source.file_name() else {
            continue;
        };
        println!("cargo:rerun-if-changed={}", source.display());
        let dest = profile_dir.join(name);
        if is_staged(source, &dest) {
            continue;
        }
        let _ = std::fs::remove_file(&dest);
        // 同一个卷上硬链接即可（不额外占 ~150 MB，也能立刻完成）；跨卷退回复制。
        if std::fs::hard_link(source, &dest).is_err() {
            if let Err(e) = std::fs::copy(source, &dest) {
                println!(
                    "cargo:warning=铺 {} 到 {} 失败：{e}",
                    source.display(),
                    dest.display()
                );
            }
        }
    }
}

/// 目标文件是否已经是源文件的同版本副本（大小一致且修改时间不早于源）。
#[cfg(windows)]
fn is_staged(source: &Path, dest: &Path) -> bool {
    let (Ok(a), Ok(b)) = (source.metadata(), dest.metadata()) else {
        return false;
    };
    if !a.is_file() || !b.is_file() || a.len() != b.len() {
        return false;
    }
    match (a.modified(), b.modified()) {
        (Ok(a), Ok(b)) => b >= a,
        _ => false,
    }
}
