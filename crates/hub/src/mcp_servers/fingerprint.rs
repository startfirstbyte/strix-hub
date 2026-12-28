use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Bind approval to the tool definition independently of JSON object insertion order.
pub(crate) fn fingerprint(tool: &Value) -> anyhow::Result<String> {
    let mut definition = json!({"name":tool["name"],"description":tool["description"],"inputSchema":tool["inputSchema"]});
    definition.sort_all_objects();
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(
        &definition,
    )?)))
}

#[test]
fn nested_key_order_does_not_change_approval() {
    let a = json!({"name":"x","inputSchema":{"properties":{"x":1,"y":2}}});
    let mut b = json!({"inputSchema":{"properties":{"y":2,"x":1}},"name":"x"});
    assert_eq!(fingerprint(&a).unwrap(), fingerprint(&b).unwrap());
    b["description"] = json!("changed");
    assert_ne!(fingerprint(&a).unwrap(), fingerprint(&b).unwrap());
}
