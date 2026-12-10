use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
};

use super::public_schemas::embedded_schema;

use jsonschema::Validator;
use serde_json::Value;

fn validator(schema: &str) -> Validator {
    let schema = serde_json::from_str(schema).expect("embedded schema is valid JSON");
    jsonschema::draft202012::new(&schema).expect("embedded schema is valid Draft 2020-12")
}

pub static SPEC: LazyLock<Validator> = LazyLock::new(|| {
    validator(include_str!(
        "../../../../resources/schemas/analysis-spec-v2.schema.json"
    ))
});

pub static RESULT: LazyLock<Validator> = LazyLock::new(|| {
    validator(include_str!(
        "../../../../resources/schemas/analysis-result-v2.schema.json"
    ))
});

type Validators = Mutex<HashMap<String, Arc<Validator>>>;
static VALIDATORS: LazyLock<Validators> = LazyLock::new(|| Mutex::new(HashMap::new()));

pub fn public_schema(name: &str) -> Option<Value> {
    embedded_schema(name)
        .map(|data| serde_json::from_str(data).expect("embedded schema is valid JSON"))
}

pub fn named_valid(name: &str, value: &Value) -> bool {
    let validator = {
        let mut validators = VALIDATORS.lock().expect("schema cache is available");
        if let Some(known) = validators.get(name) {
            Arc::clone(known)
        } else {
            let Some(data) = embedded_schema(name) else {
                return false;
            };
            let compiled = Arc::new(validator(data));
            validators.insert(name.to_owned(), Arc::clone(&compiled));
            compiled
        }
    };
    valid(&validator, value)
}

pub fn valid(validator: &Validator, value: &Value) -> bool {
    validator.is_valid(value)
}
