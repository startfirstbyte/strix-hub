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
