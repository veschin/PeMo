use pemo_runner::{run_recipe, EngineConfig};
use std::env;
use std::fs;

fn load_recipe(name: &str) -> Result<String, String> {
    match name {
        "llm-docs" => Ok(include_str!("../../../recipes/llm-docs.yaml").to_string()),
        "llm-docs-python" => Ok(include_str!("../../../recipes/llm-docs-python.yaml").to_string()),
        "llm-docs-java" => Ok(include_str!("../../../recipes/llm-docs-java.yaml").to_string()),
        "llm-docs-java-real" => {
            Ok(include_str!("../../../recipes/llm-docs-java-real.yaml").to_string())
        }
        "unit-tests-java" => Ok(include_str!("../../../recipes/unit-tests-java.yaml").to_string()),
        "llm-docs-js-ts" => Ok(include_str!("../../../recipes/llm-docs-js-ts.yaml").to_string()),
        "llm-docs-rust" => Ok(include_str!("../../../recipes/llm-docs-rust.yaml").to_string()),
        "llm-docs-go" => Ok(include_str!("../../../recipes/llm-docs-go.yaml").to_string()),
        "llm-docs-ruby" => Ok(include_str!("../../../recipes/llm-docs-ruby.yaml").to_string()),
        "unit-tests" => Ok(include_str!("../../../recipes/unit-tests.yaml").to_string()),
        other => fs::read_to_string(format!("recipes/{other}.yaml"))
            .map_err(|e| format!("cannot load recipe {other}: {e}")),
    }
}

fn main() {
    let config = match EngineConfig::from_env() {
        Ok(config) => config,
        Err(err) => {
            eprintln!("pemo-runner configuration error: {err}");
            std::process::exit(1);
        }
    };
    let recipe_name = env::var("PEMO_RECIPE").unwrap_or_else(|_| "llm-docs".to_string());
    let yaml = match env::var("PEMO_RECIPE_FILE") {
        Ok(path) => match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) => {
                eprintln!("pemo-runner cannot read recipe file {path}: {err}");
                std::process::exit(1);
            }
        },
        Err(_) => match load_recipe(&recipe_name) {
            Ok(text) => text,
            Err(err) => {
                eprintln!("{err}");
                std::process::exit(1);
            }
        },
    };
    match run_recipe(&yaml, config) {
        Ok(outcome) => {
            eprintln!(
                "pemo-runner completed: recipe={} status={} executed={} replayed={} turns={} tokens={} cost_usd={:.6}",
                recipe_name,
                outcome.status,
                outcome.steps_executed,
                outcome.steps_replayed,
                outcome.usage.turns,
                outcome.usage.tokens,
                outcome.usage.cost_usd
            );
        }
        Err(err) => {
            eprintln!("pemo-runner failed: {err}");
            std::process::exit(1);
        }
    }
}
