use assert_cmd::Command;
use predicates::prelude::*;
use serde_json::Value;
use std::fs;
use std::path::Path;

#[test]
fn check_creates_persistent_cache_file() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("sample.ts");
    fs::write(
        &source,
        r#"
function raises() {
  throw new Error("x");
}
"#,
    )
    .unwrap();

    for _ in 0..2 {
        Command::cargo_bin("throw-trace")
            .unwrap()
            .current_dir(temp.path())
            .args(["check", source.to_str().unwrap()])
            .assert()
            .failure()
            .stdout(predicate::str::contains("missing @throws"));
    }

    let cache = fs::read_to_string(temp.path().join(".throw-trace/cache.json")).unwrap();
    let cache: Value = serde_json::from_str(&cache).unwrap();
    let files = cache["files"].as_object().unwrap();
    assert!(!files.is_empty());

    let entry = files.values().next().unwrap();
    assert!(entry["content_hash"].is_string());
    assert!(!entry["extraction"]["signatures"].as_array().unwrap().is_empty());
}

#[test]
fn changing_source_updates_cache_file() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("sample.ts");
    fs::write(
        &source,
        r#"
function raises() {
  throw new Error("x");
}
"#,
    )
    .unwrap();

    Command::cargo_bin("throw-trace")
        .unwrap()
        .current_dir(temp.path())
        .args(["check", source.to_str().unwrap()])
        .assert()
        .failure();

    let cache_path = temp.path().join(".throw-trace/cache.json");
    let first = fs::read_to_string(&cache_path).unwrap();

    fs::write(
        &source,
        r#"
/**
 * @throws {Error} documented
 */
function raises() {
  throw new Error("x");
}
"#,
    )
    .unwrap();

    Command::cargo_bin("throw-trace")
        .unwrap()
        .current_dir(temp.path())
        .args(["check", source.to_str().unwrap()])
        .assert()
        .success()
        .stdout(predicate::str::contains("No issues found"));

    let second = fs::read_to_string(&cache_path).unwrap();
    assert_ne!(first, second);
}

#[test]
fn schema_mismatch_cache_is_ignored() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("sample.ts");
    fs::write(
        &source,
        r#"
function raises() {
  throw new Error("x");
}
"#,
    )
    .unwrap();

    Command::cargo_bin("throw-trace")
        .unwrap()
        .current_dir(temp.path())
        .args(["check", source.to_str().unwrap()])
        .assert()
        .failure()
        .stdout(predicate::str::contains("missing @throws"));

    let cache_path = temp.path().join(".throw-trace/cache.json");
    let mut cache: Value = serde_json::from_str(&fs::read_to_string(&cache_path).unwrap()).unwrap();
    cache["schema_version"] = Value::from(999);
    for entry in cache["files"].as_object_mut().unwrap().values_mut() {
        entry["extraction"]["signatures"] = Value::Array(Vec::new());
        entry["extraction"]["method_signatures"] = Value::Array(Vec::new());
        entry["extraction"]["type_relations"] = Value::Array(Vec::new());
    }
    fs::write(&cache_path, serde_json::to_string(&cache).unwrap()).unwrap();

    Command::cargo_bin("throw-trace")
        .unwrap()
        .current_dir(temp.path())
        .args(["check", source.to_str().unwrap()])
        .assert()
        .failure()
        .stdout(predicate::str::contains("missing @throws"));
}

#[test]
fn corrupt_cache_json_is_ignored() {
    let temp = tempfile::tempdir().unwrap();
    let cache_dir = temp.path().join(".throw-trace");
    fs::create_dir_all(&cache_dir).unwrap();
    fs::write(cache_dir.join("cache.json"), "{not json").unwrap();

    let source = temp.path().join("sample.ts");
    fs::write(
        &source,
        r#"
function raises() {
  throw new Error("x");
}
"#,
    )
    .unwrap();

    Command::cargo_bin("throw-trace")
        .unwrap()
        .current_dir(temp.path())
        .args(["check", source.to_str().unwrap()])
        .assert()
        .failure()
        .stdout(predicate::str::contains("missing @throws"));
}

#[test]
fn fix_uses_shared_analyzer_cache_path() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("sample.ts");
    fs::write(
        &source,
        r#"
function raises() {
  throw new Error("x");
}
"#,
    )
    .unwrap();

    Command::cargo_bin("throw-trace")
        .unwrap()
        .current_dir(temp.path())
        .args(["fix", source.to_str().unwrap()])
        .assert()
        .success();

    assert!(temp.path().join(".throw-trace/cache.json").exists());
    let fixed = fs::read_to_string(&source).unwrap();
    assert!(fixed.contains("@throws {Error}"));
}

// 無関係なファイルの変更で diagnostics キャッシュ全体が無効化されないこと。
// fingerprint がワークスペース全体のソースハッシュに依存していると、
// 1ファイルの変更で全関数のキャッシュが miss する
#[test]
fn unrelated_file_change_keeps_diagnostic_cache_entries() {
    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("a.ts");
    let unrelated = temp.path().join("b.ts");
    fs::write(
        &target,
        r#"
function raises() {
  throw new Error("x");
}
"#,
    )
    .unwrap();
    fs::write(&unrelated, "export const x = 1;\n").unwrap();

    Command::cargo_bin("throw-trace")
        .unwrap()
        .current_dir(temp.path())
        .args(["check", "."])
        .assert()
        .code(1);

    let cache_path = temp.path().join(".throw-trace/cache.json");
    let first: Value = serde_json::from_str(&fs::read_to_string(&cache_path).unwrap()).unwrap();
    let first_diags = first["diagnostics"].as_object().unwrap().clone();
    assert!(!first_diags.is_empty(), "diagnostics cache should be populated");

    // 無関係ファイルだけを変更する（関数は含まれないので diagnostics エントリは増えない）
    fs::write(&unrelated, "export const x = 1;\nexport const y = 2;\n").unwrap();

    Command::cargo_bin("throw-trace")
        .unwrap()
        .current_dir(temp.path())
        .args(["check", "."])
        .assert()
        .code(1);

    let second: Value = serde_json::from_str(&fs::read_to_string(&cache_path).unwrap()).unwrap();
    let second_diags = second["diagnostics"].as_object().unwrap();

    for (key, entry) in &first_diags {
        let second_entry = second_diags
            .get(key)
            .unwrap_or_else(|| panic!("diagnostic entry {key} should survive unrelated change"));
        assert_eq!(
            second_entry["dependency_fingerprint"], entry["dependency_fingerprint"],
            "dependency fingerprint must not change when an unrelated file changes"
        );
    }
}

#[test]
fn moved_workspace_reuses_cache_without_rewriting_it() {
    let temp = tempfile::tempdir().unwrap();
    let original = temp.path().join("original");
    let moved = temp.path().join("moved");
    fs::create_dir_all(original.join("src")).unwrap();
    let source = "function inner() { throw new Error('x'); }\nfunction outer() { inner(); }";
    fs::write(original.join("src/sample.ts"), source).unwrap();

    let check = |root: &Path| {
        Command::cargo_bin("throw-trace")
            .unwrap()
            .current_dir(root)
            .arg("check")
            .arg(root.join("src/sample.ts"))
            .assert()
            .code(1)
            .stdout(predicate::str::contains("missing @throws"));
    };
    check(&original);
    let cache_path = ".throw-trace/cache.json";
    let raw = fs::read_to_string(original.join(cache_path)).unwrap();
    assert!(!raw.contains("original"));
    let cache: Value = serde_json::from_str(&raw).unwrap();
    assert!(cache["files"][Path::new("src").join("sample.ts").to_str().unwrap()].is_object());
    assert!(!cache["diagnostics"].as_object().unwrap().is_empty());

    // 再計算で同じ JSON が書き直された場合も検出する。
    let marked = format!("{raw}\n\n");
    fs::write(original.join(cache_path), &marked).unwrap();
    fs::rename(&original, &moved).unwrap();
    check(&moved);
    assert_eq!(fs::read_to_string(moved.join(cache_path)).unwrap(), marked);
}

#[test]
fn external_source_is_checked_without_storing_its_path() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("local.ts"), "export const local = 1;").unwrap();
    let external = temp.path().join("external.ts");
    fs::write(&external, "function outside() { throw new Error(); }").unwrap();
    Command::cargo_bin("throw-trace")
        .unwrap()
        .current_dir(&root)
        .args(["check", "local.ts"])
        .arg(external)
        .assert()
        .code(1)
        .stdout(predicate::str::contains("outside"));
    let raw = fs::read_to_string(root.join(".throw-trace/cache.json")).unwrap();
    assert!(raw.contains("local.ts"));
    assert!(!raw.contains("external.ts"));
}

#[test]
#[ignore = "requires tsserver installed"]
fn cached_definition_follows_re_exports_but_ignores_unrelated_projects() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(
        root.join("app.ts"),
        "import { run } from './api'; export function main() { run(); }",
    )
    .unwrap();
    fs::write(root.join("api.ts"), "export { run } from './safe';").unwrap();
    fs::write(root.join("safe.ts"), "export function run() {}").unwrap();
    fs::write(root.join("unsafe.ts"), "export function run() { throw new Error(); }").unwrap();
    let check = || {
        Command::cargo_bin("throw-trace")
            .unwrap()
            .current_dir(root)
            .args(["check", "app.ts"])
            .assert()
    };
    check().success();
    let path = root.join(".throw-trace/cache.json");
    let raw = fs::read_to_string(&path).unwrap();
    let cache: Value = serde_json::from_str(&raw).unwrap();
    assert!(!cache["definitions"].as_object().unwrap().is_empty());
    let marked = format!("{raw}\n");
    fs::write(&path, &marked).unwrap();
    fs::create_dir_all(root.join(".tmp/cold-cli-123")).unwrap();
    fs::write(root.join(".tmp/cold-cli-123/package.json"), "{}").unwrap();
    check().success();
    assert_eq!(fs::read_to_string(path).unwrap(), marked);
    fs::write(root.join("api.ts"), "export { run } from './unsafe';").unwrap();
    check().code(1).stdout(predicate::str::contains("Error"));
}

#[test]
#[ignore = "requires tsserver installed"]
fn imported_type_change_invalidates_diagnostics_across_cycle() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("tsconfig.json"), r#"{"compilerOptions":{"paths":{"@api":["./api.ts"]}}}"#)
        .unwrap();
    fs::write(root.join("app.ts"), "import type { Allowed } from '@api';\n/** @throws {Allowed} */\nexport function main() { throw new TypeError(); }").unwrap();
    fs::write(
        root.join("api.ts"),
        "export type { Allowed } from './errors'; export type Kind = string;",
    )
    .unwrap();
    let errors = root.join("errors.ts");
    fs::write(&errors, "export type Allowed = Error;").unwrap();
    let check = || {
        Command::cargo_bin("throw-trace")
            .unwrap()
            .current_dir(root)
            .args(["check", "app.ts"])
            .assert()
    };
    check().success();
    fs::write(&errors, "import type { Kind } from './api'; export type Allowed = Kind;").unwrap();
    check().code(1).stdout(predicate::str::contains("TypeError"));
}

#[test]
#[ignore = "requires tsserver installed"]
fn unchanged_check_needs_no_node_and_new_resolution_candidates_invalidate_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("api")).unwrap();
    fs::write(
        root.join("app.ts"),
        "import { run } from './api'; export function main() { run(); }",
    )
    .unwrap();
    fs::write(root.join("api/index.ts"), "export function run() {}").unwrap();
    fs::write(
        root.join("observe.cjs"),
        "require('node:fs').writeFileSync(process.env.MARKER, 'started')",
    )
    .unwrap();
    let marker = root.join("node-started");
    let run = |action: &str| {
        Command::cargo_bin("throw-trace")
            .unwrap()
            .current_dir(root)
            .env("MARKER", &marker)
            .env("NODE_OPTIONS", "--require=./observe.cjs")
            .args([action, "app.ts"])
            .assert()
    };
    run("check").success();
    fs::remove_file(&marker).unwrap();
    run("check").success();
    assert!(!marker.exists(), "unchanged check started Node");
    run("fix").success();
    if marker.exists() {
        fs::remove_file(&marker).unwrap();
    }
    run("fix").success().stdout(predicate::str::contains("Fixed 0"));
    run("check").success();
    assert!(!marker.exists(), "unchanged fix or check started Node");
    fs::write(root.join("api.ts"), "export function run() { throw new Error(); }").unwrap();
    run("check").code(1).stdout(predicate::str::contains("Error"));
    fs::remove_file(root.join("api.ts")).unwrap();
    run("check").success();
}

#[test]
#[ignore = "requires tsserver installed"]
fn excluded_global_declarations_are_still_check_inputs() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("tsconfig.json"), r#"{"include":["*.ts"]}"#).unwrap();
    fs::write(
        root.join("app.ts"),
        "/** @throws {Allowed} */\nexport function main() { throw new TypeError(); }",
    )
    .unwrap();
    let types = root.join("types.test.ts");
    let check = || {
        Command::cargo_bin("throw-trace")
            .unwrap()
            .current_dir(root)
            .args(["check", "app.ts", "--exclude", "**/*.test.ts"])
            .assert()
    };
    check().code(1);
    fs::write(&types, "export {}; declare global { type Allowed = Error; }").unwrap();
    check().success();
    fs::write(&types, "export {}; declare global { type Allowed = string; }").unwrap();
    check().code(1).stdout(predicate::str::contains("TypeError"));
}

#[test]
#[ignore = "requires tsserver installed"]
fn changing_one_branch_reuses_the_other_and_drops_disconnected_files() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(
        root.join("left.ts"),
        "import { run } from './api'; export function left() { run(); }",
    )
    .unwrap();
    fs::write(
        root.join("right.ts"),
        "import { safe } from './safe'; export function right() { safe(); }",
    )
    .unwrap();
    fs::write(root.join("safe.ts"), "export function safe() {}").unwrap();
    fs::write(root.join("api.ts"), "export { run } from './leaf';").unwrap();
    fs::write(root.join("leaf.ts"), "export function run() {}").unwrap();
    // Observe actual compiler I/O without constraining the order of graph traversal.
    fs::write(
        root.join("observe.cjs"),
        r"
        const fs = require('node:fs')
        const read = fs.readFileSync
        const path = require('node:path')
        fs.readFileSync = function(file, ...args) {
            if (typeof file === 'string' && path.basename(file) === 'safe.ts')
                fs.writeFileSync(process.env.MARKER, 'read')
            return read.call(this, file, ...args)
        }
        require('node:module').syncBuiltinESMExports()
    ",
    )
    .unwrap();
    let marker = root.join("read-marker");
    let check = || {
        Command::cargo_bin("throw-trace")
            .unwrap()
            .current_dir(root)
            .env("NODE_OPTIONS", "--require=./observe.cjs")
            .env("MARKER", &marker)
            .args(["check", "left.ts", "right.ts"])
            .assert()
    };
    check().success();
    fs::remove_file(&marker).unwrap();
    fs::write(root.join("leaf.ts"), "export function run() { throw new Error(); }").unwrap();
    check().code(1).stdout(predicate::str::contains("left"));
    assert!(!marker.exists(), "unrelated source read by Node");
    fs::write(root.join("api.ts"), "export { safe as run } from './safe';").unwrap();
    check().success();
    let cache_path = root.join(".throw-trace/cache.json");
    let before = fs::read(&cache_path).unwrap();
    fs::remove_file(root.join("leaf.ts")).unwrap();
    check().success();
    assert_eq!(fs::read(cache_path).unwrap(), before);
}

#[test]
#[ignore = "requires tsserver installed"]
fn excluded_module_edits_stop_before_type_checking_but_global_changes_propagate() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("tsconfig.json"), r#"{"include":["*.ts"]}"#).unwrap();
    fs::write(
        root.join("app.ts"),
        "/** @throws {Allowed} */\nexport function main() { throw new TypeError(); }",
    )
    .unwrap();
    let excluded = root.join("sample.test.ts");
    fs::write(&excluded, "export const label = 'first';").unwrap();
    fs::write(
        root.join("observe.cjs"),
        r"
        if (process.argv[1]?.includes('tsserver'))
            require('node:fs').writeFileSync(process.env.MARKER, 'started')
    ",
    )
    .unwrap();
    let marker = root.join("server-started");
    let check = || {
        Command::cargo_bin("throw-trace")
            .unwrap()
            .current_dir(root)
            .env("NODE_OPTIONS", "--require=./observe.cjs")
            .env("MARKER", &marker)
            .args(["check", ".", "--exclude", "**/*.test.ts"])
            .assert()
    };
    check().code(1);
    fs::remove_file(&marker).unwrap();
    fs::write(&excluded, "export const label = 'second';").unwrap();
    check().code(1).stdout(predicate::str::contains("TypeError"));
    assert!(!marker.exists());
    fs::write(&excluded, "export {}; declare global { type Allowed = Error; }").unwrap();
    check().success();
    assert!(marker.exists());
}
