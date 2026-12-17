use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let Ok(out_dir) = env::var("OUT_DIR").map(PathBuf::from) else {
        return;
    };

    embed_windows_icon(&out_dir, &target_env);

    if target_env != "msvc" {
        stage_webview2_loader(&out_dir);
    }
}

fn embed_windows_icon(out_dir: &Path, target_env: &str) {
    let Ok(manifest_dir) = env::var("CARGO_MANIFEST_DIR").map(PathBuf::from) else {
        return;
    };
    let ico = manifest_dir.join("../../assets/brand/icon.ico");
    println!("cargo:rerun-if-changed={}", ico.display());
    if !ico.is_file() {
        return;
    }

    let rc_path = out_dir.join("app_icon.rc");
    let ico_escaped = ico.to_string_lossy().replace('\\', "/");
    let rc_body = format!("1 ICON \"{}\"\n", ico_escaped);
    if fs::write(&rc_path, rc_body).is_err() {
        return;
    }

    if target_env == "msvc" {
        let res_path = out_dir.join("app_icon.res");
        let ok = Command::new("rc.exe")
            .args(["/nologo", "/fo"])
            .arg(&res_path)
            .arg(&rc_path)
            .status()
            .is_ok_and(|s| s.success())
            || Command::new("llvm-rc")
                .arg("/fo")
                .arg(&res_path)
                .arg(&rc_path)
                .status()
                .is_ok_and(|s| s.success());
        if ok && res_path.is_file() {
            println!("cargo:rustc-link-arg-bin=mdrs={}", res_path.display());
        }
    } else {
        let obj_path = out_dir.join("app_icon.o");
        let ok = Command::new("windres")
            .args(["-O", "coff", "-o"])
            .arg(&obj_path)
            .arg(&rc_path)
            .status()
            .is_ok_and(|s| s.success());
        if ok && obj_path.is_file() {
            println!("cargo:rustc-link-arg-bin=mdrs={}", obj_path.display());
        }
    }
}

fn stage_webview2_loader(out_dir: &Path) {
    let arch_dir = match env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default().as_str() {
        "x86_64" | "arm64ec" => "x64",
        "x86" => "x86",
        "aarch64" => "arm64",
        _ => return,
    };

    let Some(build_dir) = out_dir.parent().and_then(|p| p.parent()) else {
        return;
    };
    let Some(profile_dir) = build_dir.parent() else {
        return;
    };

    let Ok(entries) = fs::read_dir(build_dir) else {
        return;
    };
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with("webview2-com-sys-") {
            continue;
        }
        let dll = entry
            .path()
            .join("out")
            .join(arch_dir)
            .join("WebView2Loader.dll");
        if !dll.is_file() {
            continue;
        }
        let mtime = dll
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        if best.as_ref().is_none_or(|(prev, _)| mtime >= *prev) {
            best = Some((mtime, dll));
        }
    }

    let Some((_, src_dll)) = best else {
        return;
    };

    let mut targets = vec![profile_dir.join("WebView2Loader.dll")];
    let deps_dir = profile_dir.join("deps");
    if deps_dir.is_dir() {
        targets.push(deps_dir.join("WebView2Loader.dll"));
    }

    let src_len = src_dll.metadata().map(|m| m.len()).ok();
    for dst in targets {
        let up_to_date = dst.is_file() && dst.metadata().map(|m| m.len()).ok() == src_len;
        if !up_to_date {
            let _ = fs::copy(&src_dll, &dst);
        }
    }
}
