use std::{path::Path, process::Command};

#[test]
fn same_fixture_exercises_all_modes() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/primeira-pagina.html");
    for (mode, expected) in [
        ("tokens", "Start {"),
        ("tree", "Element {"),
        (
            "text",
            "Apollo Rust\nUma página local & aberta.\nO HTML passa por três etapas.\n",
        ),
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_apollo"))
            .arg(mode)
            .arg(&fixture)
            .output()
            .unwrap();
        assert!(result.status.success(), "{mode}: {:?}", result.stderr);
        let stdout = String::from_utf8(result.stdout).unwrap();
        if mode == "text" {
            assert_eq!(stdout, expected);
        } else {
            assert!(stdout.contains(expected), "{mode}: {stdout}");
        }
    }
}
