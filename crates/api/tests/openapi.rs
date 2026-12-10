mod common;

use std::collections::BTreeSet;

use common::spec;

const METHODS: [&str; 5] = ["get", "post", "put", "patch", "delete"];

#[test]
fn the_spec_is_valid_openapi_3_1() {
    let spec = spec();
    assert_eq!(spec["openapi"], "3.1.0");
    for (name, schema) in spec["components"]["schemas"].as_object().expect("schemas") {
        assert!(jsonschema::meta::is_valid(schema), "bad schema: {name}");
    }
}

#[test]
fn the_spec_and_the_router_list_the_same_routes() {
    let spec = spec();
    let mut documented = BTreeSet::new();
    for (path, item) in spec["paths"].as_object().expect("paths") {
        for method in METHODS.iter().filter(|m| item.get(**m).is_some()) {
            documented.insert(format!("{method} {path}"));
        }
    }
    let served: BTreeSet<String> = api::routes::all()
        .iter()
        .map(|route| format!("{} {}", route.method, route.path))
        .collect();

    assert_eq!(documented, served);
}
