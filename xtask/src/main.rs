//! Host-side workspace checks. Only the library is packaged and built for bare metal.
use std::{env, process::Command};

const USAGE: &str = "cargo xtask <quick|smoke|replay|stress|portable|ci|release-check>
  quick          format, lint and test both host configurations, then run examples
  smoke          run backlinks, review and transaction
  replay         check cross-process CSR recovery, snapshots and rollback
  stress         run the differential test over 10,000 transactions in release mode
  portable       build default and fallible writes for riscv64gc-unknown-none-elf
  ci             quick + stress + portable + verify the package
  release-check  quick + stress + portable + verified crates.io dry run (no upload)";

fn cargo(args: &[&str]) -> Command {
    eprintln!("+ cargo {}", args.join(" "));
    let mut command = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    command.args(args);
    command
}

fn run(args: &[&str]) -> Result<(), String> {
    let status = cargo(args).status().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("cargo {} failed ({status})", args.join(" ")))
    }
}

fn cargo_stdout(args: &[&str]) -> Result<String, String> {
    let output = cargo(args).output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    String::from_utf8(output.stdout).map_err(|e| e.to_string())
}

fn check_package(files: &str) -> Result<(), String> {
    for path in files.lines() {
        let root = path.split(['/', '\\']).next().unwrap_or_default();
        if matches!(root, "xtask" | ".cargo" | ".github" | "rust-toolchain.toml") {
            return Err(format!("development file in libmeros package: {path}"));
        }
    }
    Ok(())
}

fn check_leaf(tree: &str) -> Result<(), String> {
    if tree.starts_with("libmeros v") && tree.lines().count() == 1 {
        Ok(())
    } else {
        Err(format!(
            "expected libmeros with no normal or build dependencies, got\n{tree}"
        ))
    }
}

fn smoke() -> Result<(), String> {
    for name in ["backlinks", "review", "transaction"] {
        run(&["run", "--locked", "-p", "libmeros", "--example", name])?;
    }
    Ok(())
}

fn quick() -> Result<(), String> {
    let tree = cargo_stdout(&[
        "tree",
        "--locked",
        "-p",
        "libmeros",
        "--all-features",
        "--target",
        "all",
        "--edges",
        "normal,build",
        "--prefix",
        "none",
    ])?;
    check_leaf(&tree)?;
    run(&["fmt", "--all", "--check"])?;
    run(&[
        "clippy",
        "--locked",
        "--workspace",
        "--all-targets",
        "--all-features",
        "--",
        "-D",
        "warnings",
    ])?;
    run(&["test", "--locked", "--workspace"])?;
    run(&["test", "--locked", "-p", "libmeros", "--all-features"])?;
    smoke()
}

fn stress() -> Result<(), String> {
    run(&[
        "test",
        "--locked",
        "-p",
        "libmeros",
        "--release",
        "--test",
        "state_machine",
        "--",
        "--ignored",
        "--nocapture",
    ])
}

fn portable() -> Result<(), String> {
    let flags = [
        "build",
        "--locked",
        "-p",
        "libmeros",
        "--lib",
        "--target",
        "riscv64gc-unknown-none-elf",
    ];
    run(&flags)?;
    run(&[&flags[..], &["--features", "fallible-writes"]].concat())
}

fn main() -> Result<(), String> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.len() > 1 {
        return Err(USAGE.into());
    }
    match args.first().map(String::as_str).unwrap_or("help") {
        "help" | "--help" | "-h" => {
            println!("{USAGE}");
            Ok(())
        }
        "quick" => quick(),
        "smoke" => smoke(),
        "replay" => run(&[
            "test",
            "--locked",
            "-p",
            "libmeros",
            "--test",
            "codec_file_recovery",
            "--test",
            "codec_hardening",
            "--test",
            "codec",
            "--test",
            "snapshot_composition",
            "--test",
            "transaction",
            "--test",
            "read_consistency",
            "--test",
            "common_store",
            "--test",
            "contracts",
        ]),
        "stress" => stress(),
        "portable" => portable(),
        mode @ ("ci" | "release-check") => {
            quick()?;
            stress()?;
            portable()?;
            check_package(&cargo_stdout(&[
                "package", "--locked", "-p", "libmeros", "--list",
            ])?)?;
            if mode == "release-check" {
                run(&["publish", "--locked", "-p", "libmeros", "--dry-run"])
            } else {
                run(&["package", "--locked", "-p", "libmeros"])
            }
        }
        _ => Err(USAGE.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::{check_leaf, check_package};

    #[test]
    fn host_tools_and_toolchain_settings_stay_out_of_the_crate() {
        assert!(check_package(".cargo_vcs_info.json\nCargo.lock\nsrc/lib.rs\n").is_ok());
        for path in [
            "xtask/src/main.rs",
            ".cargo/config.toml",
            ".github\\workflows\\ci.yml",
            "rust-toolchain.toml",
        ] {
            assert!(check_package(path).is_err(), "{path}");
        }
    }

    #[test]
    fn a_new_direct_dependency_blocks_the_check() {
        assert!(check_leaf("libmeros v0.1.0 (/work tree)\n").is_ok());
        assert!(check_leaf("libmeros v0.1.0\nhelper v0.2.0\n").is_err());
        assert!(check_leaf("").is_err());
    }
}
