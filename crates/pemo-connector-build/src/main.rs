use pemo_connector_build::diff::{diff_manifests, render_migration};
use pemo_connector_build::{check_drift, generate_to_dir, load_manifest};
use std::path::PathBuf;
use std::process::exit;

fn argument(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|arg| arg == flag)
        .and_then(|index| args.get(index + 1).cloned())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = args.first().map(|s| s.as_str()) else {
        eprintln!(
            "usage: pemo-connector-build <generate|check|validate|diff|migrate> --manifest <path> [--out <dir>] | diff --old <a> --new <b> | migrate --old <a> --new <b> [--out <file>]"
        );
        exit(2);
    };
    if command == "diff" || command == "migrate" {
        let (Some(old_path), Some(new_path)) = (argument(&args, "--old"), argument(&args, "--new"))
        else {
            eprintln!("--old and --new are required for {command}");
            exit(2);
        };
        let old_manifest = match load_manifest(PathBuf::from(&old_path).as_path()) {
            Ok(manifest) => manifest,
            Err(error) => {
                eprintln!("{}", error.to_json());
                exit(1);
            }
        };
        let new_manifest = match load_manifest(PathBuf::from(&new_path).as_path()) {
            Ok(manifest) => manifest,
            Err(error) => {
                eprintln!("{}", error.to_json());
                exit(1);
            }
        };
        if command == "diff" {
            let report = diff_manifests(&old_manifest, &new_manifest);
            println!("{}", report.to_json());
            if !report.compatible {
                exit(1);
            }
            return;
        }
        let sql = match render_migration(&old_manifest, &new_manifest) {
            Ok(sql) => sql,
            Err(error) => {
                eprintln!("{}", error.to_json());
                exit(1);
            }
        };
        if let Some(out) = argument(&args, "--out") {
            let out_path = PathBuf::from(&out);
            let temp_path = out_path.with_extension(format!("tmp.{}", std::process::id()));
            if let Err(error) = std::fs::write(&temp_path, sql.as_bytes())
                .and_then(|_| std::fs::rename(&temp_path, &out_path))
            {
                let _ = std::fs::remove_file(&temp_path);
                eprintln!(
                    "{}",
                    serde_json::json!({"error": {"code": "migration_write_failed", "message": error.to_string(), "retryable": false}})
                );
                exit(1);
            }
            println!(
                "{}",
                serde_json::json!({"ok": true, "out": out, "bytes": sql.len()})
            );
        } else {
            print!("{sql}");
        }
        return;
    }
    let Some(manifest_path) = argument(&args, "--manifest") else {
        eprintln!("--manifest is required");
        exit(2);
    };
    let path = PathBuf::from(manifest_path);
    let manifest = match load_manifest(&path) {
        Ok(manifest) => manifest,
        Err(error) => {
            eprintln!("{}", error.to_json());
            exit(1);
        }
    };
    let result = match command {
        "validate" => {
            println!(
                "{}",
                serde_json::json!({"ok": true, "connector": manifest.name, "entities": manifest.entities.len(), "operations": manifest.operations.len()})
            );
            Ok(())
        }
        "generate" => {
            let Some(out) = argument(&args, "--out") else {
                eprintln!("--out is required for generate");
                exit(2);
            };
            generate_to_dir(&manifest, &PathBuf::from(&out)).map(|files| {
                println!(
                    "{}",
                    serde_json::json!({"ok": true, "connector": manifest.name, "artifacts": files})
                );
            })
        }
        "check" => {
            let Some(out) = argument(&args, "--out") else {
                eprintln!("--out is required for check");
                exit(2);
            };
            check_drift(&manifest, &PathBuf::from(&out)).map(|_| {
                println!(
                    "{}",
                    serde_json::json!({"ok": true, "connector": manifest.name, "drift": false})
                );
            })
        }
        other => {
            eprintln!("unknown command {other}");
            exit(2);
        }
    };
    match result {
        Ok(()) => {}
        Err(error) => {
            eprintln!("{}", error.to_json());
            exit(1);
        }
    }
}
