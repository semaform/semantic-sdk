//! Runs the program as the scripts do.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc::channel;
use std::time::Duration;

use semaform_model::Code;
use serde_json::{Value, json};

fn crates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates")
}

fn minimal() -> String {
    let path = "semaform-model/tests/fixtures/ossie-f04ba81/examples/minimal.yaml";
    std::fs::read_to_string(crates().join(path)).expect("the example")
}

fn run(requests: &[Value]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ossie-judge"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("it starts");
    let mut input = child.stdin.take().expect("its input");
    for request in requests {
        writeln!(input, "{request}").expect("it reads");
    }
    drop(input);
    child.wait_with_output().expect("it ends")
}

fn answers(requests: &[Value]) -> Vec<Value> {
    let output = run(requests);
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).expect("UTF-8");
    text.lines()
        .map(|line| serde_json::from_str(line).expect("JSON"))
        .collect()
}

/// What it says about a document with this name and text.
fn document(name: &str, text: &str) -> Value {
    let folder = std::env::temp_dir().join(format!("ossie-judge-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder");
    let path = folder.join(name);
    std::fs::write(&path, text).expect("a file");
    let request = json!({"id": "it", "kind": "document", "path": path});
    let answer = answers(&[request]).remove(0);
    std::fs::remove_dir_all(&folder).expect("it was there");
    answer
}

fn codes(answer: &Value) -> Vec<&str> {
    let all = answer["diagnostics"].as_array().expect("a list");
    all.iter()
        .map(|it| it[0].as_str().expect("a code"))
        .collect()
}

#[test]
fn a_good_document_is_accepted() {
    assert_eq!(
        document("good.yaml", &minimal()),
        json!({"id": "it", "verdict": "accepted", "diagnostics": [], "message": ""})
    );
}

#[test]
fn each_step_can_refuse() {
    let load = document("load.yaml", &minimal().replace("0.3.0.dev0", "9"));
    assert_eq!(load["verdict"], "refused");
    assert_eq!(codes(&load), ["OSS020"]);
    assert!(load["message"].as_str().expect("a text").contains("OSS020"));

    let sql = "COUNT(orders.order_id)";
    let resolve = document(
        "resolve.yaml",
        &minimal().replace(sql, "SUM(orders.missing)"),
    );
    assert_eq!(resolve["verdict"], "refused");
    assert_eq!(codes(&resolve).len(), 1, "{resolve}");

    let check = document("check.yaml", &minimal().replace(sql, "SUM(1) + 'a'"));
    assert_eq!(check["verdict"], "refused");
    assert_eq!(codes(&check).len(), 1, "{check}");
    assert_ne!(codes(&check), codes(&resolve));
}

#[test]
fn a_warning_is_kept_and_does_not_refuse() {
    let path = crates().join("semaform-model/tests/cases/uncovered_key.yaml");
    let request = json!({"id": "it", "kind": "document", "path": path});
    let answer = answers(&[request]).remove(0);
    assert_eq!(answer["verdict"], "accepted");
    assert_eq!(answer["diagnostics"], json!([["OSS048", "warning", 1]]));
    assert_eq!(answer["message"], "");
}

#[test]
fn the_same_code_is_counted() {
    let answer = document("keys.yaml", &format!("{}\na: 1\nb: 2\n", minimal()));
    assert_eq!(answer["diagnostics"], json!([["OSS032", "error", 2]]));
}

#[test]
fn many_problems_are_all_counted() {
    let mut text = minimal();
    for number in 0..1_500 {
        text.push_str(&format!("\nkey{number}: 1"));
    }
    let answer = document("many.yaml", &text);
    assert_eq!(answer["diagnostics"], json!([["OSS032", "error", 1_500]]));
}

#[test]
fn the_extension_decides() {
    let answer = document("a.json", &minimal());
    assert_eq!(answer["verdict"], "refused");
    assert_eq!(codes(&answer), [Code::Syntax.as_str()]);
}

#[test]
fn expressions_are_only_parsed() {
    let found = answers(&[
        json!({"id": "a", "kind": "expression", "text": "NO_SUCH(x)"}),
        json!({"id": "b", "kind": "expression", "text": "SUM("}),
    ]);
    assert_eq!(found[0]["verdict"], "accepted");
    assert_eq!(found[1]["id"], "b");
    assert_eq!(found[1]["verdict"], "refused");
    assert_eq!(codes(&found[1]).len(), 1);
    assert_ne!(found[1]["message"], "");
}

#[test]
fn a_missing_file_is_not_judged() {
    let request = json!({"id": "it", "kind": "document", "path": "/no/such/file.yaml"});
    let answer = answers(&[request]).remove(0);
    assert_eq!(answer["verdict"], "not judged");
    let message = answer["message"].as_str().expect("a text");
    assert!(!message.is_empty() && !message.contains("/no/such"));
}

#[test]
fn a_file_that_is_too_large_is_refused_and_not_missing() {
    let text = format!("{}\n# {}\n", minimal(), "x".repeat(17 << 20));
    assert_eq!(document("large.yaml", &text)["verdict"], "refused");
}

#[test]
fn each_request_is_answered_before_the_next() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ossie-judge"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("it starts");
    let mut input = child.stdin.take().expect("its input");
    let output = BufReader::new(child.stdout.take().expect("its output"));
    let (send, receive) = channel();
    std::thread::spawn(move || {
        for line in output.lines() {
            send.send(line).expect("the test listens");
        }
    });
    let mut found = Vec::new();
    for id in ["a", "b"] {
        writeln!(
            input,
            "{}",
            json!({"id": id, "kind": "expression", "text": "x"})
        )
        .expect("it reads");
        found.push(receive.recv_timeout(Duration::from_secs(20)));
    }
    child.kill().expect("it runs");
    child.wait().expect("it ends");
    for (id, line) in ["a", "b"].iter().zip(found) {
        let line = line.expect("an answer in time").expect("a line");
        assert!(line.contains(&format!("\"id\":\"{id}\"")), "{line}");
    }
}

#[test]
fn a_bad_request_ends_the_program() {
    for request in [json!({}), json!({"id": "a", "kind": "other", "text": ""})] {
        assert!(!run(&[request]).status.success());
    }
}
