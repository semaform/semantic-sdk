//! Compares the loader's idea of a well-shaped document with the pinned schema.
//!
//! Only reading, the version check and decoding are compared. Checks across
//! elements go further than the schema and do not run here.

use std::collections::BTreeSet;

use jsonschema::Validator;
use serde_json::{Value, json};

use crate::diagnostic::{Report, Sink};
use crate::limits::LoadLimits;
use crate::loader::has_supported_version;
use crate::reader::{Format, read};

const SCHEMA: &str = include_str!("../../tests/fixtures/ossie-f04ba81/ossie-schema.json");
const FULL: &str = include_str!("full.json");

/// Constraints that never reject a document by themselves.
const NEVER_REPORTED: [&str; 6] = [
    // Failures of both branches are reported for the `anyOf`.
    "/$defs/Expression/anyOf/0/required",
    "/$defs/Expression/anyOf/1/required",
    // The root repeats these, and nothing refers to this definition as a whole.
    "/$defs/SemanticModel/additionalProperties",
    "/$defs/SemanticModel/required",
    // A condition, and a constraint that only applies when the condition holds.
    "/$defs/Source/else/if/properties/kind/const",
    "/$defs/TableSource/properties/kind/const",
];

fn parse(text: &str) -> Value {
    serde_json::from_str(text).expect("valid JSON")
}

fn shape_errors(document: &Value) -> Report {
    let limits = LoadLimits::default();
    let mut sink = Sink::new("test.json", &limits);
    let text = document.to_string();
    if let Some(root) = read(&text, Format::Json, &limits, &mut sink)
        && has_supported_version(&root, &mut sink)
    {
        super::decode(&root, &mut sink);
    }
    sink.finish()
}

/// Compares both verdicts, and notes which schema keywords rejected the document.
fn compare(validator: &Validator, document: &Value, what: &str, hit: &mut BTreeSet<String>) {
    let errors: Vec<_> = validator.iter_errors(document).collect();
    let report = shape_errors(document);
    assert_eq!(
        errors.is_empty(),
        report.diagnostics.is_empty(),
        "{what}\nschema: {:?}\nloader: {:#?}",
        errors.iter().map(ToString::to_string).collect::<Vec<_>>(),
        report.diagnostics
    );
    hit.extend(errors.iter().map(|error| error.schema_path().to_string()));
}

/// Every pointer in a document, from the root down.
fn pointers(value: &Value, at: &str, found: &mut Vec<String>) {
    found.push(at.to_owned());
    match value {
        Value::Object(members) => {
            for (key, member) in members {
                let key = key.replace('~', "~0").replace('/', "~1");
                pointers(member, &format!("{at}/{key}"), found);
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                pointers(item, &format!("{at}/{index}"), found);
            }
        }
        _ => {}
    }
}

fn delete(document: &mut Value, pointer: &str) {
    let (parent, last) = pointer.rsplit_once('/').expect("not the root");
    match document.pointer_mut(parent).expect("the parent") {
        Value::Object(members) => {
            members.remove(last);
        }
        Value::Array(items) => {
            items.remove(last.parse().expect("an index"));
        }
        other => panic!("{other} has no members"),
    }
}

#[test]
fn the_loader_and_the_schema_agree_on_shape() {
    let schema = parse(SCHEMA);
    let validator = jsonschema::validator_for(&schema).expect("a schema");
    let full = parse(FULL);
    assert!(validator.is_valid(&full));
    let mut hit = BTreeSet::new();
    compare(&validator, &full, "unchanged", &mut hit);

    let mut places = Vec::new();
    pointers(&full, "", &mut places);
    let mut compared = 0;
    for place in &places {
        let mut change = |what: String, edit: &dyn Fn(&mut Value)| {
            let mut document = full.clone();
            edit(&mut document);
            compare(&validator, &document, &format!("{place}: {what}"), &mut hit);
            compared += 1;
        };
        if !place.is_empty() {
            change("deleted".into(), &|document| delete(document, place));
        }
        for value in [
            Value::Null,
            json!(0),
            json!(""),
            json!([]),
            json!({}),
            json!(true),
            json!("x"),
        ] {
            change(format!("replaced with {value}"), &|document| {
                *document.pointer_mut(place).unwrap() = value.clone();
            });
        }
        match full.pointer(place).unwrap() {
            Value::Object(_) => change("with another key".into(), &|document| {
                document.pointer_mut(place).unwrap()["unexpected"] = json!(1);
            }),
            Value::Array(_) => change("with a repeat".into(), &|document| {
                let items = document.pointer_mut(place).unwrap().as_array_mut().unwrap();
                items.extend(items.first().cloned());
            }),
            _ => {}
        }
    }
    assert!(compared > 800, "only {compared} documents");
    assert_eq!(unused_constraints(&schema, &hit), NEVER_REPORTED);
}

/// Where the schema has a constraint that rejected no document.
fn unused_constraints(schema: &Value, hit: &BTreeSet<String>) -> Vec<String> {
    const CONSTRAINTS: [&str; 9] = [
        "required",
        "minLength",
        "minItems",
        "uniqueItems",
        "enum",
        "const",
        "anyOf",
        "oneOf",
        "additionalProperties",
    ];
    let mut places = Vec::new();
    pointers(schema, "", &mut places);
    places.retain(|place| {
        let (parent, last) = place.rsplit_once('/').unwrap_or_default();
        let allows_any =
            last == "additionalProperties" && schema.pointer(place) == Some(&json!(true));
        CONSTRAINTS.contains(&last)
            && !allows_any
            && !parent.ends_with("/properties")
            && !hit.contains(place)
    });
    places
}

#[test]
fn every_member_of_every_enumeration_loads() {
    let schema = parse(SCHEMA);
    let validator = jsonschema::validator_for(&schema).expect("a schema");
    let field = "/datasets/0/fields/0";
    let places = [
        ("DataType", format!("{field}/datatype")),
        ("DataType", "/metrics/0/datatype".to_owned()),
        (
            "DefaultAggregation",
            format!("{field}/extended_metadata/default_aggregation"),
        ),
        (
            "DefaultTimeGranularity",
            format!("{field}/extended_metadata/default_time_granularity"),
        ),
        (
            "DesiredDirection",
            "/metrics/0/extended_metadata/desired_direction".to_owned(),
        ),
        ("Cardinality", "/relationships/0/cardinality".to_owned()),
    ];
    let definitions = schema["$defs"].as_object().unwrap();
    for (name, definition) in definitions {
        let Some(members) = definition["enum"].as_array() else {
            continue;
        };
        let mut tried = 0;
        for (_, place) in places.iter().filter(|(used, _)| used == name) {
            for member in members {
                let mut document = parse(FULL);
                *document.pointer_mut(place).expect(place) = member.clone();
                assert!(validator.is_valid(&document));
                assert_eq!(shape_errors(&document).diagnostics, [], "{place}: {member}");
                tried += 1;
            }
        }
        assert!(tried > 0, "{name} is not tried anywhere");
    }
}
