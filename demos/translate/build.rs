// Generate spoken test phrases locally. These fixtures never open a microphone.
use std::{env, fs, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    for (name, voice, text) in [
        (
            "ko",
            "Yuna",
            "안녕하세요. 서울로 가는 다음 기차는 오후 세 시 삼십 분에 출발합니다. 사 번 승강장으로 가 주세요.",
        ),
        (
            "en",
            "Samantha",
            "Good morning. The next train to Seoul leaves at three thirty in the afternoon. Please go to platform number four.",
        ),
    ] {
        let path = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join(format!("{name}.wav"));
        let _ = fs::remove_file(&path);
        let done = Command::new("/usr/bin/say")
            .args(["-v", voice, "-r", "155", "-o"])
            .arg(&path)
            .args(["--file-format=WAVE", "--data-format=LEI16@24000", text])
            .output()
            .is_ok_and(|r| r.status.success());
        if !done || !path.metadata().is_ok_and(|m| m.len() > 48000) {
            fs::write(path, []).unwrap();
        }
    }
}
