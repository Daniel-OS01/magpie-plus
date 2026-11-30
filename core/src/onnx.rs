//! Where the ONNX Runtime library comes from.
//!
//! Standard Windows and macOS builds link it into the binary (`ort`'s prebuilt).
//! Dynamic Windows builds ship the CPU DLL beside the executable. On Linux the
//! prebuilt needs glibc 2.38, which leaves out Ubuntu 22.04 and Debian 12, so
//! there `ort` is built with `load-dynamic` and the bundles ship Microsoft's
//! own `libonnxruntime.so` (glibc 2.27), fetched by
//! `scripts/fetch-onnxruntime.sh`. Every model constructor calls
//! [`ensure_runtime`] first, so a missing library is a plain error in the
//! model status instead of a panic inside `ort`.

/// Load the ONNX Runtime library once. A no-op where it is linked in.
pub fn ensure_runtime() -> anyhow::Result<()> {
    #[cfg(any(target_os = "linux", all(windows, feature = "dynamic-ort")))]
    {
        use std::sync::OnceLock;
        static LOADED: OnceLock<Result<(), String>> = OnceLock::new();
        LOADED
            .get_or_init(|| {
                let tried = candidates();
                let path = tried.iter().find(|p| p.is_file()).ok_or_else(|| {
                    let list = tried.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ");
                    format!("ONNX Runtime library not found (looked in {list})")
                })?;
                ort::init_from(path).map_err(|e| format!("load {}: {e}", path.display()))?.commit();
                log::info!("onnx runtime loaded from {}", path.display());
                Ok(())
            })
            .clone()
            .map_err(anyhow::Error::msg)
    }
    #[cfg(not(any(target_os = "linux", all(windows, feature = "dynamic-ort"))))]
    Ok(())
}

/// Check an explicit development override before the packaged locations.
#[cfg(any(target_os = "linux", all(windows, feature = "dynamic-ort"), test))]
fn candidates() -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    if let Some(p) = std::env::var_os("ORT_DYLIB_PATH").filter(|p| !p.is_empty()) {
        out.push(std::path::PathBuf::from(p));
    }
    if let Ok(exe) = std::env::current_exe() {
        #[cfg(any(target_os = "linux", all(test, not(windows))))]
        {
            out.push(exe.with_file_name("../lib/magpie/libonnxruntime.so"));
            out.push(exe.with_file_name("libonnxruntime.so"));
        }
        #[cfg(windows)]
        out.push(exe.with_file_name("onnxruntime.dll"));
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    #[cfg(not(windows))]
    fn the_bundle_folder_is_looked_in_after_the_override() {
        let c = super::candidates();
        let names: Vec<String> = c.iter().map(|p| p.to_string_lossy().replace('\\', "/")).collect();
        let bundle = names.iter().position(|p| p.ends_with("/../lib/magpie/libonnxruntime.so")).expect("bundle folder");
        let beside = names.iter().position(|p| p.ends_with("/libonnxruntime.so") && !p.contains("/lib/magpie/")).expect("beside the binary");
        assert!(bundle < beside);
        if std::env::var_os("ORT_DYLIB_PATH").is_some_and(|p| !p.is_empty()) {
            assert_eq!(bundle, 1, "the override comes first");
        }
    }

    #[test]
    #[cfg(windows)]
    fn windows_runtime_is_resolved_beside_the_executable() {
        let candidates = super::candidates();
        assert_eq!(
            candidates.last(),
            Some(&std::env::current_exe().unwrap().with_file_name("onnxruntime.dll"))
        );
    }
}
