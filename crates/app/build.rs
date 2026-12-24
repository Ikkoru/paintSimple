use std::path::{Path, PathBuf};
use std::process::Command;

// The canvas shader's entry points and their profiles. Shader model 4
// runs on every D3D11 device of feature level 10_0 and up, the levels
// the render thread asks for.
const SHADERS: [(&str, &str); 4] =
    [("vs_full", "vs_4_0"), ("ps_image", "ps_4_0"), ("vs_mark", "vs_4_0"), ("ps_mark", "ps_4_0")];

fn main() {
    // The manifest goes in through a resource script: an absolute
    // /MANIFESTINPUT: linker argument breaks when the path holds a comma.
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=assets/app.ico");
    embed_resource::compile("app.rc", version_macros()).manifest_required().unwrap();
    compile_shaders();
    delay_load();
}

/// The package's version for app.rc's version resource: as four numbers
/// and as a string.
fn version_macros() -> [String; 2] {
    let v = env!("CARGO_PKG_VERSION");
    let numbers = v.split(['-', '+']).next().unwrap_or(v).replace('.', ",");
    [format!("VERSION_NUMBERS={numbers},0"), format!("VERSION_STRING=\"{v}\"")]
}

/// The DLLs behind file dialogs, the clipboard's OLE formats, drag and
/// drop, COM, the registry and the update check load when first called rather than at
/// start-up (PLAN.md, Start-up budget): the `windows` crate imports every
/// function it calls statically, so each would otherwise load, with its
/// dependencies, before `main` runs. `py -3 research/probes/pe_info.py`
/// lists the static imports that remain.
fn delay_load() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    for dll in ["shell32.dll", "ole32.dll", "advapi32.dll", "winhttp.dll"] {
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{dll}");
    }
    println!("cargo:rustc-link-arg-bins=delayimp.lib");
}

/// Compiles `src/canvas.hlsl` to bytecode in OUT_DIR at build time, so the
/// program creates its shaders at start-up without loading a compiler.
fn compile_shaders() {
    println!("cargo:rerun-if-changed=src/canvas.hlsl");
    println!("cargo:rerun-if-env-changed=FXC");
    let fxc = find_fxc();
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    for (entry, profile) in SHADERS {
        let dst = out.join(format!("{entry}.cso"));
        let res = Command::new(&fxc)
            .args(["/nologo", "/WX", "/O3", "/T", profile, "/E", entry, "/Fo"])
            .arg(&dst)
            .arg("src/canvas.hlsl")
            .output()
            .unwrap_or_else(|e| panic!("could not run {}: {e}", fxc.display()));
        if !res.status.success() {
            panic!(
                "fxc failed on {entry} ({profile}):\n{}{}",
                String::from_utf8_lossy(&res.stdout),
                String::from_utf8_lossy(&res.stderr)
            );
        }
    }
}

/// The Windows SDK's HLSL compiler: `FXC` if set, else the newest SDK's
/// x64 build, from a developer prompt's `WindowsSdkVerBinPath` or under
/// `Program Files (x86)\Windows Kits\10\bin`.
fn find_fxc() -> PathBuf {
    if let Some(p) = std::env::var_os("FXC") {
        return p.into();
    }
    if let Some(dir) = std::env::var_os("WindowsSdkVerBinPath") {
        let p = Path::new(&dir).join("x64").join("fxc.exe");
        if p.is_file() {
            return p;
        }
    }
    let root = std::env::var_os("ProgramFiles(x86)")
        .map_or_else(|| PathBuf::from(r"C:\Program Files (x86)"), PathBuf::from)
        .join(r"Windows Kits\10\bin");
    // Version folders such as 10.0.26100.0, newest first by number.
    let version = |p: &Path| -> Vec<u32> {
        p.file_name().and_then(|n| n.to_str()).map_or(vec![], |n| n.split('.').filter_map(|s| s.parse().ok()).collect())
    };
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| !version(p).is_empty())
        .collect();
    dirs.sort_by_key(|p| std::cmp::Reverse(version(p)));
    dirs.push(root.clone());
    for d in dirs {
        let p = d.join("x64").join("fxc.exe");
        if p.is_file() {
            return p;
        }
    }
    panic!(
        "fxc.exe, the Windows SDK's HLSL compiler, was not found: looked at %FXC%, %WindowsSdkVerBinPath%\\x64 \
         and {}\\<version>\\x64. Install the Windows SDK, or set FXC to fxc.exe's path.",
        root.display()
    );
}
