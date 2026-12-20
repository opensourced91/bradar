use super::*;
use std::ffi::OsStr;

const URL: &str = "http://127.0.0.1:3999";

#[test]
fn opener_command_on_macos_is_open_with_only_the_url() {
    let command = opener_command("macos", URL).expect("macOS has an opener");
    assert_eq!(command.get_program(), OsStr::new("open"));
    assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        vec![OsStr::new(URL)],
        "the URL is the opener's only argument, never a shell"
    );
}

#[test]
fn opener_command_on_linux_is_xdg_open_with_only_the_url() {
    let command = opener_command("linux", URL).expect("Linux has an opener");
    assert_eq!(command.get_program(), OsStr::new("xdg-open"));
    assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        vec![OsStr::new(URL)],
        "the URL is the opener's only argument, never a shell"
    );
}

#[test]
fn unsupported_systems_have_no_opener_and_do_not_spawn() {
    assert!(opener_command("windows", URL).is_none());
    let err = open_with("windows", URL).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::Unsupported);
}
