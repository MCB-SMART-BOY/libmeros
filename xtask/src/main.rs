//! Host-side checks. The library and its lockfile stay independent.
use std::{env, process::Command};

const USAGE: &str = "cargo xtask <quick|smoke|replay|stress|portable|ci|release-check>
  quick          format, lint and test both host configurations, then run examples
  smoke          run backlinks, review and transaction
  replay         check cross-process CSR recovery, snapshots and rollback
  stress         run the 10,000-step differential test in release mode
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
        run(&["run", "--locked", "--example", name])?;
    }
    Ok(())
}

fn quick() -> Result<(), String> {
    let tree = cargo(&[
        "tree",
        "--locked",
        "--all-features",
        "--target",
        "all",
        "--edges",
        "normal,build",
        "--prefix",
        "none",
    ])
    .output()
    .map_err(|e| e.to_string())?;
    if !tree.status.success() {
        return Err(String::from_utf8_lossy(&tree.stderr).into_owned());
    }
    check_leaf(&String::from_utf8_lossy(&tree.stdout))?;
    for manifest in ["Cargo.toml", "xtask/Cargo.toml"] {
        run(&["fmt", "--manifest-path", manifest, "--check"])?;
        run(&[
            "clippy",
            "--locked",
            "--manifest-path",
            manifest,
            "--all-targets",
            "--all-features",
            "--",
            "-D",
            "warnings",
        ])?;
    }
    run(&["test", "--locked", "--manifest-path", "xtask/Cargo.toml"])?;
    run(&["test", "--locked"])?;
    run(&["test", "--locked", "--all-features"])?;
    smoke()
}

fn stress() -> Result<(), String> {
    run(&[
        "test",
        "--locked",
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
            if mode == "release-check" {
                run(&["publish", "--locked", "--dry-run"])
            } else {
                run(&["package", "--locked"])
            }
        }
        _ => Err(USAGE.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::check_leaf;

    #[test]
    fn a_new_direct_dependency_blocks_the_check() {
        assert!(check_leaf("libmeros v0.1.0 (/work tree)\n").is_ok());
        assert!(check_leaf("libmeros v0.1.0\nhelper v0.2.0\n").is_err());
        assert!(check_leaf("").is_err());
    }
}
