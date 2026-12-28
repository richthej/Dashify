//! Compiles every HLSL entry point to bytecode at build time, so shader errors fail the build
//! and the app never pays for shader compilation at startup.
use std::{env, fs, path::Path};
use windows::Win32::Graphics::Direct3D::{Fxc::*, ID3DBlob};
use windows::core::PCSTR;

fn blob(b: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()) }
}

fn main() {
    println!("cargo:rerun-if-changed=shaders");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets");
    let out = env::var("OUT_DIR").unwrap();
    let common = fs::read_to_string("shaders/common.hlsli").unwrap();
    let mut index = String::new();
    let mut failed = false;
    let mut files: Vec<_> = fs::read_dir("shaders").unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    for path in files {
        if path.extension().and_then(|e| e.to_str()) != Some("hlsl") {
            continue;
        }
        let name = path.file_stem().unwrap().to_str().unwrap().to_string();
        let body = fs::read_to_string(&path).unwrap();
        let src = format!("{common}\n#line 1 \"{name}.hlsl\"\n{body}");
        let target = if name.starts_with("vs_") { c"vs_5_0" } else { c"ps_5_0" };
        let (mut code, mut errs) = (None, None);
        let r = unsafe {
            D3DCompile(
                src.as_ptr() as _, src.len(), PCSTR::null(), None, None,
                PCSTR(c"main".as_ptr() as _), PCSTR(target.as_ptr() as _),
                D3DCOMPILE_OPTIMIZATION_LEVEL3 | D3DCOMPILE_ENABLE_STRICTNESS, 0,
                &mut code, Some(&mut errs),
            )
        };
        if let Some(e) = &errs {
            let text = String::from_utf8_lossy(blob(e)).to_string();
            for l in text.lines().filter(|l| l.len() > 1).filter(|l| r.is_err() || !l.contains("X3571") && !l.contains("X4000")) {
                println!("cargo:warning={name}: {}", l.trim_end_matches('\0'));
            }
        }
        match (r, code) {
            (Ok(()), Some(c)) => {
                fs::write(Path::new(&out).join(format!("{name}.dxbc")), blob(&c)).unwrap();
                index += &format!(
                    "pub static {}: &[u8] = include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{name}.dxbc\"));\n",
                    name.to_uppercase()
                );
            }
            _ => failed = true,
        }
    }
    fs::write(Path::new(&out).join("shaders.rs"), index).unwrap();
    if failed {
        panic!("shader compilation failed");
    }
    let res = Path::new(&out).join("app.res");
    fs::write(&res, resources()).unwrap();
    println!("cargo:rustc-link-arg-bins={}", res.display());
}

/// Icon, manifest and version info as a compiled .res file, written by hand so no resource compiler is needed.
fn resources() -> Vec<u8> {
    let mut o = vec![];
    entry(&mut o, 0, 0, &[]);
    let ico = fs::read("assets/dashify.ico").unwrap();
    let n = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    let mut group = ico[..6].to_vec();
    for i in 0..n {
        let e = &ico[6 + i * 16..22 + i * 16];
        let (len, at) = (u32::from_le_bytes(e[8..12].try_into().unwrap()) as usize, u32::from_le_bytes(e[12..16].try_into().unwrap()) as usize);
        entry(&mut o, 3, i as u16 + 1, &ico[at..at + len]);
        group.extend_from_slice(&e[..12]);
        group.extend_from_slice(&(i as u16 + 1).to_le_bytes());
    }
    entry(&mut o, 14, 1, &group);
    entry(&mut o, 24, 1, MANIFEST.as_bytes());

    let v: Vec<u16> = env::var("CARGO_PKG_VERSION").unwrap().split('.').map(|p| p.parse().unwrap_or(0)).collect();
    let (ms, ls) = ((v[0] as u32) << 16 | v[1] as u32, (v[2] as u32) << 16);
    let fixed: Vec<u8> = [0xFEEF_04BDu32, 0x0001_0000, ms, ls, ms, ls, 0x3F, 0, 0x0004_0004, 1, 0, 0, 0].iter().flat_map(|d| d.to_le_bytes()).collect();
    let text = env::var("CARGO_PKG_VERSION").unwrap();
    let strings: Vec<Vec<u8>> = [("FileDescription", "Dashify"), ("ProductName", "Dashify"), ("FileVersion", &text), ("ProductVersion", &text), ("OriginalFilename", "dashify.exe")]
        .iter().map(|(k, v)| node(k, &wide(v), v.encode_utf16().count() as u16 + 1, 1, &[])).collect();
    let table = node("040904B0", &[], 0, 1, &strings);
    let info = node("StringFileInfo", &[], 0, 1, &[table]);
    let tr = node("Translation", &[0x09, 0x04, 0xB0, 0x04], 4, 0, &[]);
    let var = node("VarFileInfo", &[], 0, 1, &[tr]);
    entry(&mut o, 16, 1, &node("VS_VERSION_INFO", &fixed, fixed.len() as u16, 0, &[info, var]));
    o
}
fn wide(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(|c| c.to_le_bytes()).collect()
}
fn pad(o: &mut Vec<u8>) {
    while !o.len().is_multiple_of(4) {
        o.push(0);
    }
}
fn entry(o: &mut Vec<u8>, kind: u16, name: u16, data: &[u8]) {
    pad(o);
    o.extend((data.len() as u32).to_le_bytes());
    o.extend(32u32.to_le_bytes());
    for id in [kind, name] {
        o.extend([0xFF, 0xFF]);
        o.extend(id.to_le_bytes());
    }
    o.extend(0u32.to_le_bytes());
    let (flags, lang) = if kind == 0 { (0u16, 0u16) } else { (0x1030, 0x0409) };
    o.extend(flags.to_le_bytes());
    o.extend(lang.to_le_bytes());
    o.extend([0; 8]);
    o.extend(data);
}
/// One node of a version-info tree.
fn node(key: &str, value: &[u8], value_len: u16, text: u16, kids: &[Vec<u8>]) -> Vec<u8> {
    let mut o = vec![0, 0];
    o.extend(value_len.to_le_bytes());
    o.extend(text.to_le_bytes());
    o.extend(wide(key));
    pad(&mut o);
    o.extend(value);
    for k in kids {
        pad(&mut o);
        o.extend(k);
    }
    let n = (o.len() as u16).to_le_bytes();
    o[..2].copy_from_slice(&n);
    o
}

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="Dashify" version="1.0.0.0" processorArchitecture="*"/>
  <dependency><dependentAssembly><assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/></dependentAssembly></dependency>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges><requestedExecutionLevel level="asInvoker" uiAccess="false"/></requestedPrivileges></security></trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application><supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/></application></compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings>
    <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
  </windowsSettings></application>
</assembly>"#;
