use super::*;

fn args(list: &[&str]) -> Vec<OsString> {
    list.iter().map(OsString::from).collect()
}

fn run(data_dir: Option<&str>, port: u16) -> Result<Cli, String> {
    run_open(data_dir, port, false)
}

fn run_open(data_dir: Option<&str>, port: u16, open: bool) -> Result<Cli, String> {
    Ok(Cli::Run(Options {
        data_dir: data_dir.map(PathBuf::from),
        port,
        open,
    }))
}

#[test]
fn parse_args_accepts_data_dir_and_rejects_the_rest() {
    assert_eq!(parse_args(args(&[])), run(None, DEFAULT_PORT));
    assert_eq!(
        parse_args(args(&["--data-dir", "/tmp/x"])),
        run(Some("/tmp/x"), DEFAULT_PORT)
    );
    assert_eq!(parse_args(args(&["--help"])), Ok(Cli::Help));
    assert!(parse_args(args(&["--data-dir"])).is_err()); // missing value
    assert!(parse_args(args(&["--data-dir", ""])).is_err()); // empty value
    assert!(parse_args(args(&["--data-dir", "a", "--data-dir", "b"])).is_err());
    assert!(parse_args(args(&["--bogus"])).is_err());
    assert!(parse_args(args(&["config.toml"])).is_err()); // the old positional arg
}

#[test]
fn parse_args_reads_the_port_alone_or_with_data_dir() {
    assert_eq!(parse_args(args(&["--port", "3999"])), run(None, 3999));
    assert_eq!(
        parse_args(args(&["--port", "1", "--data-dir", "/d"])),
        run(Some("/d"), 1)
    );
    assert_eq!(
        parse_args(args(&["--data-dir", "/d", "--port", "65535"])),
        run(Some("/d"), 65535)
    );
}

#[test]
fn parse_args_reads_version() {
    assert_eq!(parse_args(args(&["--version"])), Ok(Cli::Version));
    assert_eq!(parse_args(args(&["-V"])), Ok(Cli::Version));
    assert_eq!(
        parse_args(args(&["--data-dir", "/d", "--port", "3999", "--version"])),
        Ok(Cli::Version)
    );
    // Like --help, it answers at once: later arguments are not read.
    assert_eq!(
        parse_args(args(&["--version", "--bogus"])),
        Ok(Cli::Version)
    );
    assert_eq!(
        parse_args(args(&["--version", "--version"])),
        Ok(Cli::Version)
    );
    assert!(parse_args(args(&["--bogus", "--version"])).is_err());
}

#[test]
fn parse_args_reads_open_and_rejects_it_twice() {
    assert_eq!(
        parse_args(args(&["--open"])),
        run_open(None, DEFAULT_PORT, true)
    );
    assert_eq!(
        parse_args(args(&["--port", "1", "--open", "--data-dir", "/d"])),
        run_open(Some("/d"), 1, true)
    );
    assert_eq!(parse_args(args(&["--open", "--version"])), Ok(Cli::Version));
    assert_eq!(parse_args(args(&["--version", "--open"])), Ok(Cli::Version));
    let err = parse_args(args(&["--open", "--open"])).unwrap_err();
    assert!(err.contains("--open"), "{err}");
    assert!(parse_args(args(&["--open", "--open", "--port", "1"])).is_err());
}

#[test]
fn parse_args_rejects_bad_ports() {
    for bad in [
        &["--port"][..], // missing value
        &["--port", ""],
        &["--port", "0"], // "any free port" is not a dashboard address
        &["--port", "00"],
        &["--port", "65536"],
        &["--port", "99999999999"],
        &["--port", "-1"],
        &["--port", "+80"],
        &["--port", " 80"],
        &["--port", "80a"],
        &["--port", "http"],
        &["--port", "3000", "--port", "3001"],
    ] {
        let err = parse_args(args(bad)).unwrap_err();
        assert!(err.contains("--port"), "{bad:?}: {err}");
    }
}
