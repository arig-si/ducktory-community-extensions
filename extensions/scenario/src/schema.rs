use serde_json::{Map, Value, json};

/// What Scenario says about an input that JSON Schema has no word for, or that only helps to fill it.
const NOTES: [&str; 12] = [
    "description",
    "hint",
    "default",
    "kind",
    "step",
    "maxSize",
    "minDuration",
    "maxDuration",
    "backgroundBehavior",
    "maskFrom",
    "modelTypes",
    "color",
];

/// The JSON Schema of `inputs`, which Scenario describes in a form of its own.
pub(crate) fn of(inputs: &[Value]) -> Value {
    let mut properties = Map::new();
    let mut required = Vec::new();
    for input in inputs {
        let Some(name) = input["name"].as_str() else {
            continue;
        };
        if input["required"]["always"] == true {
            required.push(name);
        }
        properties.insert(name.into(), property(input));
    }
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": required,
        "properties": properties,
    })
}

fn property(input: &Value) -> Value {
    let mut schema = match input["type"].as_str().unwrap_or_default() {
        "boolean" => json!({"type": "boolean"}),
        "number" => number(input),
        "number_array" => array(input, number(input)),
        "string" => {
            let mut schema = json!({"type": "string"});
            copy(input, "minLength", &mut schema, "minLength");
            copy(input, "maxLength", &mut schema, "maxLength");
            schema
        }
        "model" => json!({"type": "string"}),
        "file" => file(input["description"].as_str().unwrap_or_default()),
        "string_array" | "model_array" => array(input, json!({"type": "string"})),
        "file_array" => array(input, file("")),
        "inputs_array" => {
            let inputs = input["inputs"].as_array().map(Vec::as_slice);
            array(input, of(inputs.unwrap_or_default()))
        }
        _ => json!({}),
    };
    if input["type"]
        .as_str()
        .is_some_and(|name| name.ends_with("_array"))
    {
        copy(input, "allowedValues", &mut schema["items"], "enum");
    } else {
        copy(input, "allowedValues", &mut schema, "enum");
    }
    let described = schema["description"].is_string();
    for note in NOTES
        .into_iter()
        .filter(|note| !described || *note != "description")
    {
        copy(input, note, &mut schema, note);
    }
    let mut conditions = input["required"].clone();
    if let Some(conditions) = conditions.as_object_mut() {
        conditions.remove("always");
        if !conditions.is_empty() {
            schema["requiredWhen"] = json!(conditions);
        }
    }
    schema
}

fn number(input: &Value) -> Value {
    let mut schema = json!({"type": "number"});
    copy(input, "min", &mut schema, "minimum");
    copy(input, "max", &mut schema, "maximum");
    schema
}

fn file(what: &str) -> Value {
    let description = format!("{what} A Scenario asset id or a data URL.");
    json!({"type": "string", "description": description.trim_start()})
}

/// Scenario's `minLength` and `maxLength` of an array count its items.
fn array(input: &Value, items: Value) -> Value {
    let mut schema = json!({"type": "array", "items": items});
    copy(input, "minLength", &mut schema, "minItems");
    copy(input, "maxLength", &mut schema, "maxItems");
    schema
}

fn copy(from: &Value, name: &str, to: &mut Value, keyword: &str) {
    match &from[name] {
        Value::Null => {}
        Value::Array(values) if name == "allowedValues" && values.is_empty() => {}
        value => to[keyword] = value.clone(),
    }
}
