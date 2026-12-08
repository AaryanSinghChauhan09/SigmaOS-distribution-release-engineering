#![forbid(unsafe_code)]
//! SigmaOS-distribution-release-engineering — distro release CLI.
//!
//! Commands:
//!   show [KEY...]                 os-release values (all if none)
//!   get <KEY>                     one value
//!   set <KEY=VAL>...              update /etc/os-release (atomic+.bak)
//!   validate                      spec-check merged os-release
//!   version / codename            distro version + codename
//!   release-add <codename> <ver> <date> <stable|testing|eol> [notes]
//!   release-rm <codename> <ver>
//!   releases                      list point releases
//!
//! Env: SIGMAOS_OS_RELEASE_ETC/USR, SIGMAOS_DISTREL_STATE.

use std::process::ExitCode;

use distribution_release_engineering::{
    codename, distro_version, get, load, load_registry, remove_release, set, upsert_release,
    validate, PointRelease, ReleaseStatus,
};

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("sigmaos-distrel: {msg}");
    ExitCode::from(1)
}

fn usage() -> ExitCode {
    eprintln!(
        "usage: sigmaos-distrel <show|get|set|validate|version|codename|release-add|release-rm|releases> ..."
    );
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first() else {
        return usage();
    };
    match cmd.as_str() {
        "show" => match load() {
            Ok(m) => {
                if args.len() == 1 {
                    for (k, v) in &m {
                        println!("{k}={v}");
                    }
                } else {
                    for k in args.iter().skip(1) {
                        println!("{}={}", k, m.get(k).cloned().unwrap_or_default());
                    }
                }
                ExitCode::SUCCESS
            }
            Err(e) => fail(format!("cannot load os-release: {e}")),
        },
        "get" => {
            let Some(key) = args.get(1) else {
                return usage();
            };
            match get(key) {
                Ok(v) => {
                    println!("{v}");
                    ExitCode::SUCCESS
                }
                Err(e) => fail(format!("get failed: {e}")),
            }
        }
        "set" => {
            if args.len() < 2 {
                return usage();
            }
            let mut pairs = Vec::new();
            for kv in args.iter().skip(1) {
                let Some((k, v)) = kv.split_once('=') else {
                    return fail(format!("bad KEY=VAL: {kv}"));
                };
                pairs.push((k.to_string(), v.to_string()));
            }
            match set(&pairs) {
                Ok(()) => {
                    println!("updated {} keys", pairs.len());
                    ExitCode::SUCCESS
                }
                Err(e) => fail(format!("set failed: {e}")),
            }
        }
        "validate" => match load() {
            Ok(m) => {
                let problems = validate(&m);
                if problems.is_empty() {
                    println!("os-release OK ({} keys)", m.len());
                    ExitCode::SUCCESS
                } else {
                    for p in &problems {
                        eprintln!("problem: {p}");
                    }
                    ExitCode::from(1)
                }
            }
            Err(e) => fail(format!("cannot load: {e}")),
        },
        "version" => match distro_version() {
            Ok(v) => {
                println!("{v}");
                ExitCode::SUCCESS
            }
            Err(e) => fail(format!("version failed: {e}")),
        },
        "codename" => match codename() {
            Ok(c) => {
                println!("{c}");
                ExitCode::SUCCESS
            }
            Err(e) => fail(format!("codename failed: {e}")),
        },
        "release-add" => {
            let (Some(codename), Some(version), Some(date), Some(status)) =
                (args.get(1), args.get(2), args.get(3), args.get(4))
            else {
                return usage();
            };
            let Some(st) = ReleaseStatus::parse(status) else {
                return fail("status must be stable|testing|eol");
            };
            let notes = args.get(5..).map(|s| s.join(" ")).unwrap_or_default();
            match upsert_release(PointRelease {
                codename: codename.clone(),
                version: version.clone(),
                date: date.clone(),
                status: st,
                notes,
            }) {
                Ok(()) => {
                    println!("{codename} {version} recorded");
                    ExitCode::SUCCESS
                }
                Err(e) => fail(format!("release-add failed: {e}")),
            }
        }
        "release-rm" => {
            let (Some(codename), Some(version)) = (args.get(1), args.get(2)) else {
                return usage();
            };
            match remove_release(codename, version) {
                Ok(()) => {
                    println!("removed {codename} {version}");
                    ExitCode::SUCCESS
                }
                Err(e) => fail(format!("release-rm failed: {e}")),
            }
        }
        "releases" => match load_registry() {
            Ok(rels) => {
                for r in rels {
                    println!(
                        "{}\t{}\t{}\t{}\t{}",
                        r.codename,
                        r.version,
                        r.date,
                        r.status.as_str(),
                        r.notes
                    );
                }
                ExitCode::SUCCESS
            }
            Err(e) => fail(format!("releases failed: {e}")),
        },
        _ => usage(),
    }
}
